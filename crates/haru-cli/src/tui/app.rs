//! The interactive agent window's state machine.
//!
//! Everything here is terminal-agnostic and pure: keys in, [`Action`] out, and
//! stream events folded into a bounded transcript. The ratatui renderer and
//! the event loop live in `render.rs` / `run.rs`, so the whole UI can be
//! snapshot- and key-tested without a TTY.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::text::Line;

use crate::client::{CliEvent, PendingQuestion, RunResult, StreamEvent};
use crate::ui::{self, Palette};

use super::ansi::ansi_line;
use super::completion::{self, Completion};
use super::editor::{Editor, History};

/// Bound on the rendered scrollback: older messages are dropped (O(1) from
/// the front), so a long session costs a fixed amount of memory.
pub const TRANSCRIPT_MAX_LINES: usize = 8_000;
pub const TRANSCRIPT_MAX_MESSAGES: usize = 512;
/// One message (a single very long answer) is capped separately so it cannot
/// grow without limit while it is the only message.
pub const MESSAGE_MAX_LINES: usize = 4_000;

/// Spinner/elapsed tick used by the event loop and the demo scheduler.
pub const TICK: Duration = Duration::from_millis(66);

// ------------------------------------------------------------------ roles

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    System,
    Tool,
    Plan,
    Approval,
    Question,
}

// -------------------------------------------------------------- run phase

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunPhase {
    Idle,
    Waiting,
    Streaming,
    Tool(String),
    Retrying { attempt: u32 },
    Done,
    Failed,
    Stopped,
}

impl RunPhase {
    /// A run is in flight: spinner animates, Ctrl+C stops it, Enter queues.
    pub fn active(&self) -> bool {
        matches!(
            self,
            RunPhase::Waiting | RunPhase::Streaming | RunPhase::Tool(_) | RunPhase::Retrying { .. }
        )
    }
}

// ---------------------------------------------------------------- message

enum Content {
    /// Untrusted text: sanitized, wrapped, no markdown.
    Plain,
    /// Markdown, streamed incrementally.
    Markdown,
    /// Already styled by `ui` (one logical line, may contain escapes).
    Preformatted,
    /// A bordered plan/approval/question card.
    Card { title: String, body: Vec<String> },
}

pub struct Message {
    pub role: Role,
    pub raw: String,
    content: Content,
    width: usize,
    lines: VecDeque<Line<'static>>,
    stream: Option<ui::MarkdownStream>,
    trimmed: u64,
    spacer: bool,
}

impl Message {
    fn build(role: Role, raw: String, content: Content, width: usize, palette: Palette) -> Self {
        let mut message = Self {
            role,
            raw,
            content,
            width: width.max(8),
            lines: VecDeque::new(),
            stream: None,
            trimmed: 0,
            spacer: false,
        };
        message.rebuild(palette);
        message
    }

    pub fn spacer() -> Self {
        let mut message = Self {
            role: Role::System,
            raw: String::new(),
            content: Content::Plain,
            width: 8,
            lines: VecDeque::new(),
            stream: None,
            trimmed: 0,
            spacer: true,
        };
        message.lines.push_back(Line::default());
        message
    }

    pub fn is_spacer(&self) -> bool {
        self.spacer
    }

    pub fn user(text: &str, width: usize, palette: Palette) -> Self {
        Self::build(Role::User, text.to_string(), Content::Plain, width, palette)
    }

    pub fn system(text: &str, width: usize, palette: Palette) -> Self {
        Self::build(
            Role::System,
            text.to_string(),
            Content::Markdown,
            width,
            palette,
        )
    }

    pub fn preformatted(role: Role, text: String, width: usize, palette: Palette) -> Self {
        Self::build(role, text, Content::Preformatted, width, palette)
    }

    pub fn card(
        role: Role,
        title: &str,
        body: Vec<String>,
        width: usize,
        palette: Palette,
    ) -> Self {
        Self::build(
            role,
            String::new(),
            Content::Card {
                title: title.to_string(),
                body,
            },
            width,
            palette,
        )
    }

    /// A fresh streaming assistant message.
    pub fn assistant(width: usize, palette: Palette) -> Self {
        let width = width.max(8);
        let mut message = Self {
            role: Role::Assistant,
            raw: String::new(),
            content: Content::Markdown,
            width,
            lines: VecDeque::new(),
            stream: Some(ui::MarkdownStream::new(palette, width)),
            trimmed: 0,
            spacer: false,
        };
        message.rebuild(palette);
        message
    }

    pub fn is_streaming(&self) -> bool {
        self.stream.is_some()
    }

    pub fn lines(&self) -> &VecDeque<Line<'static>> {
        &self.lines
    }

    #[allow(dead_code)] // read by the scrollback benchmark
    pub fn trimmed(&self) -> u64 {
        self.trimmed
    }

    /// Append streamed markdown. Returns how many display lines were added
    /// before the per-message cap.
    pub fn push_delta(&mut self, delta: &str, palette: Palette) -> usize {
        if delta.is_empty() {
            return 0;
        }
        self.raw.push_str(delta);
        if self.stream.is_none() {
            self.stream = Some(ui::MarkdownStream::new(palette, self.width));
        }
        let completed = self
            .stream
            .as_mut()
            .map(|stream| stream.push_chunk(delta))
            .unwrap_or_default();
        let added = completed.len();
        for line in completed {
            self.lines.push_back(ansi_line(&line));
        }
        self.cap();
        added
    }

    /// Flush the streaming renderer: the partial line and any buffered table
    /// become display lines.
    pub fn finish_stream(&mut self) {
        let Some(mut stream) = self.stream.take() else {
            return;
        };
        for line in stream.finish() {
            self.lines.push_back(ansi_line(&line));
        }
        self.cap();
    }

    /// Re-render at a new width (resize) or palette.
    pub fn rebuild(&mut self, palette: Palette) {
        self.lines.clear();
        match &self.content {
            Content::Plain => {
                let clean = ui::sanitize_terminal(&self.raw);
                for line in clean.split('\n') {
                    for row in ui::wrap_line(line, self.width) {
                        self.lines.push_back(ansi_line(&row));
                    }
                }
            }
            Content::Markdown => {
                if self.stream.is_some() {
                    // Reconstruct streaming state (fence, table, partial line)
                    // from the raw text without losing the tail.
                    let mut stream = ui::MarkdownStream::new(palette, self.width);
                    for line in stream.push_chunk(&self.raw) {
                        self.lines.push_back(ansi_line(&line));
                    }
                    self.stream = Some(stream);
                } else {
                    for line in ui::render_markdown(&self.raw, self.width, palette) {
                        self.lines.push_back(ansi_line(&line));
                    }
                }
            }
            Content::Preformatted => {
                for logical in self.raw.split('\n') {
                    for row in ui::wrap_line(logical, self.width) {
                        self.lines.push_back(ansi_line(&row));
                    }
                }
            }
            Content::Card { title, body } => {
                for line in ui::card_lines(title, body, self.width, palette) {
                    self.lines.push_back(ansi_line(&line));
                }
            }
        }
        self.cap();
    }

    fn cap(&mut self) {
        while self.lines.len() > MESSAGE_MAX_LINES {
            self.lines.pop_front();
            self.trimmed += 1;
        }
    }
}

// -------------------------------------------------------------- transcript

/// Bounded message list. Front eviction is O(1); windowing only walks the
/// messages needed to reach the viewport.
pub struct Transcript {
    messages: VecDeque<Message>,
    dropped: u64,
    max_lines: usize,
    max_messages: usize,
}

impl Default for Transcript {
    fn default() -> Self {
        Self::new(TRANSCRIPT_MAX_LINES, TRANSCRIPT_MAX_MESSAGES)
    }
}

impl Transcript {
    pub fn new(max_lines: usize, max_messages: usize) -> Self {
        Self {
            messages: VecDeque::new(),
            dropped: 0,
            max_lines: max_lines.max(1),
            max_messages: max_messages.max(1),
        }
    }

    pub fn lines(&self) -> usize {
        self.messages.iter().map(|m| m.lines.len()).sum()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn push(&mut self, message: Message) {
        if !message.is_spacer()
            && self
                .messages
                .back()
                .map(|last| !last.is_spacer())
                .unwrap_or(false)
        {
            self.messages.push_back(Message::spacer());
        }
        self.messages.push_back(message);
        self.trim();
    }

    pub fn last(&self) -> Option<&Message> {
        self.messages.back()
    }

    /// Append a streaming delta to the newest message and re-bound.
    pub fn push_delta(&mut self, delta: &str, palette: Palette) -> usize {
        let added = match self.messages.back_mut() {
            Some(message) => message.push_delta(delta, palette),
            None => 0,
        };
        self.trim();
        added
    }

    pub fn finish_stream(&mut self) {
        if let Some(message) = self.messages.back_mut() {
            message.finish_stream();
        }
        self.trim();
    }

    pub fn trim(&mut self) {
        while self.messages.len() > self.max_messages {
            self.messages.pop_front();
            self.dropped += 1;
        }
        while self.lines() > self.max_lines && self.messages.len() > 1 {
            self.messages.pop_front();
            self.dropped += 1;
        }
    }

    pub fn rerender(&mut self, width: usize, palette: Palette) {
        for message in &mut self.messages {
            message.width = width.max(8);
            message.rebuild(palette);
        }
        self.trim();
    }

    pub fn clear(&mut self) {
        self.messages.clear();
    }

    /// Lines `[top, top + height)` of the transcript.
    pub fn visible(&self, top: usize, height: usize) -> Vec<Line<'static>> {
        let mut out = Vec::with_capacity(height);
        let mut skip = top;
        for message in &self.messages {
            if skip >= message.lines.len() {
                skip -= message.lines.len();
                continue;
            }
            for line in message.lines.iter().skip(skip).take(height - out.len()) {
                out.push(line.clone());
            }
            skip = 0;
            if out.len() >= height {
                break;
            }
        }
        out
    }
}

// ------------------------------------------------------------- completion
// (menu state lives in App; the pure candidate logic is in `completion`)

#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub query: String,
    pub selected: usize,
    pub hits: Vec<(usize, String)>,
}

impl SearchState {
    fn refresh(&mut self, history: &History) {
        self.hits = history.search(&self.query, true);
        self.selected = self.selected.min(self.hits.len().saturating_sub(1));
    }
}

// ---------------------------------------------------------------- actions

/// What a key press asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    Redraw,
    Quit,
    /// Stop the in-flight run.
    Cancel,
    /// Send this prompt (or answer) to the backend.
    Submit(String),
    /// Run a slash command (`name` without the slash).
    Slash {
        name: String,
        args: String,
    },
}

// -------------------------------------------------------------------- app

pub struct AppSetup {
    pub project: String,
    pub model: String,
    pub backend: String,
    pub account: String,
    pub thread: String,
    pub palette: Palette,
    pub width: usize,
    pub height: usize,
}

pub struct App {
    pub project: String,
    pub model: String,
    pub backend: String,
    pub account: String,
    pub thread: String,
    pub palette: Palette,
    pub transcript: Transcript,
    pub editor: Editor,
    pub history: History,
    pub completion: Option<Completion>,
    pub search: Option<SearchState>,
    pub phase: RunPhase,
    pub elapsed: Duration,
    pub tick: u64,
    pub scroll: usize,
    pub help: bool,
    pub queued: Vec<String>,
    pub last_error: Option<String>,
    pub pending_question: Option<PendingQuestion>,
    pub session_id: Option<String>,
    pub width: usize,
    pub height: usize,
    pub notice: Option<String>,
    pub turns: u64,
    pub tokens: u64,
    pub tool_calls: u64,
    run_started: Option<Instant>,
    retry_remaining: Option<Duration>,
    interrupts: u8,
    run_had_text: bool,
    demo_queue: VecDeque<(u64, CliEvent)>,
    demo_clock: u64,
    demo_active: bool,
    demo_question_pushed: bool,
}

impl App {
    pub fn new(setup: AppSetup, history: History) -> Self {
        Self {
            project: setup.project,
            model: setup.model,
            backend: setup.backend,
            account: setup.account,
            thread: setup.thread,
            palette: setup.palette,
            transcript: Transcript::default(),
            editor: Editor::new(),
            history,
            completion: None,
            search: None,
            phase: RunPhase::Idle,
            elapsed: Duration::ZERO,
            tick: 0,
            scroll: 0,
            help: false,
            queued: Vec::new(),
            last_error: None,
            pending_question: None,
            session_id: None,
            width: setup.width.max(20),
            height: setup.height.max(6),
            notice: None,
            turns: 0,
            tokens: 0,
            tool_calls: 0,
            run_started: None,
            retry_remaining: None,
            interrupts: 0,
            run_had_text: false,
            demo_queue: VecDeque::new(),
            demo_clock: 0,
            demo_active: false,
            demo_question_pushed: false,
        }
    }

    pub fn running(&self) -> bool {
        self.phase.active()
    }

    pub fn needs_animation(&self) -> bool {
        self.running() || self.demo_active
    }

    pub fn set_size(&mut self, width: usize, height: usize) {
        self.height = height.max(6);
        let width = width.max(20);
        if width != self.width {
            self.width = width;
            self.transcript.rerender(width, self.palette);
        }
    }

    pub fn tick(&mut self, now: Instant) {
        self.tick = self.tick.wrapping_add(1);
        if let Some(started) = self.run_started {
            self.elapsed = now.saturating_duration_since(started);
        }
        if let Some(remaining) = self.retry_remaining {
            let remaining = remaining.saturating_sub(TICK);
            self.retry_remaining = (!remaining.is_zero()).then_some(remaining);
        }
        self.advance_demo();
    }

    pub fn retry_remaining(&self) -> Option<Duration> {
        self.retry_remaining
    }

    // -- scrolling -------------------------------------------------------

    pub fn page(&self) -> usize {
        self.height.saturating_sub(8).max(1)
    }

    pub fn scroll_up(&mut self, lines: usize) {
        let max = self.transcript.lines().saturating_sub(1);
        self.scroll = (self.scroll + lines).min(max);
    }

    pub fn scroll_down(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_sub(lines);
    }

    pub fn scroll_to_bottom(&mut self) {
        self.scroll = 0;
    }

    /// Lines to draw in a viewport `height` rows tall, honouring the scroll
    /// offset (which counts from the bottom, 0 = follow).
    pub fn visible_transcript(&self, height: usize) -> Vec<Line<'static>> {
        let total = self.transcript.lines();
        if total == 0 || height == 0 {
            return Vec::new();
        }
        let bottom = total.saturating_sub(self.scroll.min(total));
        let top = bottom.saturating_sub(height);
        self.transcript.visible(top, bottom - top)
    }

    // -- transcript helpers ---------------------------------------------

    fn push(&mut self, message: Message) {
        let added = message.lines().len();
        self.transcript.push(message);
        if self.scroll > 0 {
            self.scroll += added;
        }
    }

    pub fn push_user(&mut self, text: &str) {
        self.push(Message::user(text, self.width, self.palette));
        self.scroll_to_bottom();
    }

    pub fn push_note(&mut self, text: &str) {
        self.push(Message::system(text, self.width, self.palette));
    }

    pub fn push_error(&mut self, text: &str) {
        let line = ui::error_line(text, self.palette);
        self.push(Message::preformatted(
            Role::System,
            line,
            self.width,
            self.palette,
        ));
    }

    pub fn push_tool(&mut self, name: &str, hint: &str, ok: Option<bool>) {
        let line = ui::tool_line(name, hint, ok, self.palette);
        self.push(Message::preformatted(
            Role::Tool,
            line,
            self.width,
            self.palette,
        ));
    }

    pub fn push_question(&mut self, pending: &PendingQuestion) {
        let mut body: Vec<String> = Vec::new();
        if let Some(header) = &pending.header {
            if !header.trim().is_empty() {
                body.push(header.clone());
            }
        }
        let mut number = 1usize;
        for item in &pending.questions {
            body.push(item.question.clone());
            for option in &item.options {
                body.push(format!("{number}) {option}"));
                number += 1;
            }
            if item.multi_select {
                body.push("(pick one or more)".to_string());
            }
            if item.allow_other {
                body.push("(or answer in your own words)".to_string());
            }
        }
        self.push(Message::card(
            Role::Question,
            "question",
            body,
            self.width,
            self.palette,
        ));
        if !pending.answerable {
            if let Some(reason) = &pending.blocked_reason {
                self.push_error(reason);
            }
        }
        self.push_note("type an answer and press Enter · Esc dismisses");
        self.pending_question = Some(pending.clone());
        self.scroll_to_bottom();
    }

    pub fn clear_question(&mut self) {
        self.pending_question = None;
    }

    /// Answer the pending demo question locally (the demo has no daemon).
    /// Option numbers ("1", "2,3") and free text both go through the same
    /// composer as a live daemon answer. Returns the note to show.
    pub fn answer_demo_question(&mut self, answer: &str) -> Result<String, String> {
        let Some(question) = self.pending_question.clone() else {
            return Err("no question is waiting".to_string());
        };
        let composed = crate::compose_question_answer(&question, answer)?;
        self.clear_question();
        Ok(format!("demo answer · {}", composed.replace('\n', " ")))
    }

    pub fn clear_transcript(&mut self) {
        self.transcript.clear();
        self.scroll = 0;
        // A pending question's card lived in the transcript; clearing it must
        // also leave answer mode, or the prompt stays an empty "answer" box
        // with no visible question.
        self.pending_question = None;
    }

    pub fn open_search(&mut self) {
        let mut search = SearchState::default();
        search.refresh(&self.history);
        self.search = Some(search);
    }

    /// Stop a running demo: no backend to abort, so settle the run locally.
    pub fn cancel_demo(&mut self) {
        if !self.demo_active {
            return;
        }
        self.demo_active = false;
        self.demo_queue.clear();
        let elapsed = self.elapsed;
        self.finish_run("cancelled", None, None, elapsed);
    }

    /// Commands the demo loop (and the run loop) can execute without a backend
    /// or config access. The real idle loop implements the full set in
    /// `run.rs`, including persistence.
    pub fn handle_local_command(&mut self, name: &str, args: &str) {
        match name {
            "help" => self.help = true,
            "status" => self.push_note(&format!(
                "project {} · thread {} · backend {} · model {}",
                self.project, self.thread, self.backend, self.model
            )),
            "clear" => self.clear_transcript(),
            "answer" => self.push_note("the demo asks its question at the end of the run"),
            "login" => self.push_note("sign-in is not available in demo mode"),
            "search" => self.open_search(),
            "new" => {
                self.thread = format!("cli-{}", uuid::Uuid::new_v4().simple());
                self.push_note(&format!("new thread {}", self.thread));
            }
            "dir" => {
                if args.is_empty() {
                    self.push_note(&format!("project {}", self.project));
                } else if std::path::Path::new(args).is_dir() {
                    self.project = args.to_string();
                    self.push_note(&format!("project {}", self.project));
                } else {
                    self.push_error(&format!("not a directory: {args}"));
                }
            }
            "model" => {
                if args.is_empty() {
                    self.push_note(&format!("model {}", self.model));
                } else {
                    self.model = args.to_string();
                    self.push_note(&format!("model {args} · not saved in demo"));
                }
            }
            other => self.push_error(&format!("unknown command /{other} · /help")),
        }
    }

    // -- run lifecycle ---------------------------------------------------

    pub fn start_run(&mut self, now: Instant) {
        self.run_started = Some(now);
        self.elapsed = Duration::ZERO;
        self.phase = RunPhase::Waiting;
        self.retry_remaining = None;
        self.run_had_text = false;
        self.scroll_to_bottom();
    }

    pub fn finish_run(
        &mut self,
        status: &str,
        error: Option<String>,
        session_id: Option<String>,
        elapsed: Duration,
    ) {
        self.finish_assistant();
        self.elapsed = elapsed;
        self.run_started = None;
        self.retry_remaining = None;
        self.session_id = session_id;
        self.phase = match status {
            "completed" => RunPhase::Done,
            s if crate::client::is_cancelled_status(s) => RunPhase::Stopped,
            _ => RunPhase::Failed,
        };
        if let Some(error) = error {
            self.last_error = Some(error.clone());
            self.push_error(&error);
        }
        let footer = ui::footer_line(
            self.turns.max(1),
            self.tool_calls,
            self.tokens,
            elapsed,
            self.palette,
        );
        self.push(Message::preformatted(
            Role::System,
            footer,
            self.width,
            self.palette,
        ));
        self.scroll_to_bottom();
    }

    pub fn finish_run_result(&mut self, result: &RunResult, elapsed: Duration) {
        self.finish_run(
            &result.status,
            result.error.clone(),
            result.session_id.clone(),
            elapsed,
        );
    }

    pub fn pop_queued(&mut self) -> Option<String> {
        if self.queued.is_empty() {
            None
        } else {
            Some(self.queued.remove(0))
        }
    }

    fn finish_assistant(&mut self) {
        self.transcript.finish_stream();
    }

    fn ensure_assistant(&mut self) {
        let open = self
            .transcript
            .last()
            .map(|m| m.role == Role::Assistant && m.is_streaming())
            .unwrap_or(false);
        if !open {
            self.push(Message::assistant(self.width, self.palette));
        }
    }

    // -- stream events ---------------------------------------------------

    pub fn on_cli_event(&mut self, event: CliEvent) {
        match event {
            CliEvent::Stream(StreamEvent::Text(text)) => {
                if text.is_empty() {
                    return;
                }
                self.retry_remaining = None;
                self.run_had_text = true;
                self.ensure_assistant();
                let added = self.transcript.push_delta(&text, self.palette);
                self.phase = RunPhase::Streaming;
                if self.scroll > 0 {
                    // Keep the viewed lines stable while new output arrives.
                    self.scroll += added;
                }
            }
            CliEvent::Stream(StreamEvent::ToolStart { name, hint }) => {
                self.finish_assistant();
                self.push_tool(&name, &hint, None);
                self.phase = RunPhase::Tool(name);
            }
            CliEvent::Stream(StreamEvent::ToolEnd { name, ok, error }) => {
                self.finish_assistant();
                self.tool_calls += 1;
                self.push_tool(&name, "", Some(ok));
                if let Some(error) = error {
                    self.push_error(&error);
                }
                self.phase = RunPhase::Waiting;
            }
            CliEvent::Stream(StreamEvent::Verification { ok, detail }) => {
                self.finish_assistant();
                let line = ui::verify_line(ok, &detail, self.palette);
                self.push(Message::preformatted(
                    Role::System,
                    line,
                    self.width,
                    self.palette,
                ));
            }
            CliEvent::Stream(StreamEvent::Step { tokens, tool_calls }) => {
                self.turns += 1;
                self.tokens = self.tokens.max(tokens);
                self.tool_calls = self.tool_calls.max(tool_calls);
            }
            CliEvent::Stream(StreamEvent::Ledger(progress)) => {
                self.finish_assistant();
                self.push_note(&progress.line());
            }
            CliEvent::Stream(StreamEvent::Retry { attempt, delay_ms }) => {
                self.finish_assistant();
                self.retry_remaining = Some(Duration::from_millis(delay_ms));
                self.phase = RunPhase::Retrying { attempt };
                self.push_note(&format!(
                    "stream dropped · retrying in {:.1}s (attempt {attempt})",
                    delay_ms as f64 / 1000.0
                ));
            }
            CliEvent::Stream(StreamEvent::Finish { summary }) => {
                self.finish_assistant();
                if !summary.trim().is_empty() && !self.run_had_text {
                    self.push(Message::system(&summary, self.width, self.palette));
                }
                self.phase = RunPhase::Done;
            }
            CliEvent::Stream(StreamEvent::Error(message)) => {
                self.finish_assistant();
                if message == "stopped" {
                    let line = ui::stopped_line(self.palette);
                    self.push(Message::preformatted(
                        Role::System,
                        line,
                        self.width,
                        self.palette,
                    ));
                    self.phase = RunPhase::Stopped;
                } else {
                    self.push_error(&message);
                    self.last_error = Some(message);
                    self.phase = RunPhase::Failed;
                }
            }
            CliEvent::Stream(StreamEvent::Notice(message)) => {
                self.push_note(&message);
            }
            CliEvent::Finish(summary) => {
                self.on_cli_event(CliEvent::Stream(StreamEvent::Finish { summary }));
            }
            CliEvent::Failed(message) => {
                self.on_cli_event(CliEvent::Stream(StreamEvent::Error(message)));
            }
            CliEvent::Plan { goal, steps, .. } => {
                self.finish_assistant();
                let body: Vec<String> = steps
                    .iter()
                    .enumerate()
                    .map(|(index, step)| format!("{}. {step}", index + 1))
                    .collect();
                self.push(Message::preformatted(
                    Role::Plan,
                    self.palette.bold(format!("plan · {goal}")),
                    self.width,
                    self.palette,
                ));
                self.push(Message::card(
                    Role::Plan,
                    "plan",
                    body,
                    self.width,
                    self.palette,
                ));
                self.phase = RunPhase::Waiting;
            }
            CliEvent::ToolApproval { sentence, .. } => {
                self.finish_assistant();
                self.push(Message::card(
                    Role::Approval,
                    "approval needed",
                    vec![
                        "tool approval".to_string(),
                        sentence,
                        "answer it in Aleph desktop · no CLI endpoint".to_string(),
                    ],
                    self.width,
                    self.palette,
                ));
                self.phase = RunPhase::Waiting;
            }
            CliEvent::ToolApprovalResolved { approved } => {
                self.push_note(&format!(
                    "tool approval {}",
                    if approved { "granted" } else { "denied" }
                ));
            }
            CliEvent::Ignore => {}
        }
    }

    // -- demo ------------------------------------------------------------

    pub fn start_demo(&mut self, now: Instant) {
        self.start_run(now);
        self.demo_queue = super::demo::events();
        self.demo_clock = 0;
        self.demo_active = true;
        self.demo_question_pushed = false;
    }

    pub fn demo_active(&self) -> bool {
        self.demo_active
    }

    fn advance_demo(&mut self) {
        if !self.demo_active {
            return;
        }
        self.demo_clock += 1;
        loop {
            match self.demo_queue.front() {
                Some((at, _)) if *at <= self.demo_clock => {
                    let (_, event) = self.demo_queue.pop_front().expect("front exists");
                    self.on_cli_event(event);
                }
                _ => break,
            }
        }
        if self.demo_queue.is_empty() {
            self.demo_active = false;
            let elapsed = self.elapsed;
            self.finish_run("completed", None, Some("demo-session".to_string()), elapsed);
            if !self.demo_question_pushed {
                self.demo_question_pushed = true;
                self.push_question(&super::demo::question());
            }
        }
    }

    // -- keys ------------------------------------------------------------

    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return Action::None;
        }
        if self.help {
            if is_ctrl(&key, 'o')
                || matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('?')
                )
            {
                self.help = false;
                return Action::Redraw;
            }
            return Action::None;
        }
        if self.search.is_some() {
            return self.on_search_key(key);
        }
        self.notice = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);

        // Ctrl+C: stop a run > clear the prompt > twice in a row exits.
        if ctrl && key.code == KeyCode::Char('c') {
            if self.running() {
                self.push_note("stopping the run…");
                return Action::Cancel;
            }
            if !self.editor.is_empty() {
                self.editor.clear();
                self.history.reset();
                self.interrupts = 0;
                return Action::Redraw;
            }
            self.interrupts += 1;
            if self.interrupts >= 2 {
                return Action::Quit;
            }
            self.notice = Some("^C · again to exit".to_string());
            return Action::Redraw;
        }
        self.interrupts = 0;

        if ctrl && key.code == KeyCode::Char('d') && self.editor.is_empty() {
            // During a run Ctrl+D detaches: the window closes, the backend
            // keeps executing the session (Ctrl+C still stops it).
            return Action::Quit;
        }
        if ctrl && key.code == KeyCode::Char('l') {
            self.clear_transcript();
            return Action::Redraw;
        }
        if is_ctrl(&key, 'o') || key.code == KeyCode::F(1) {
            self.help = true;
            return Action::Redraw;
        }
        if ctrl && key.code == KeyCode::Char('r') {
            let mut search = SearchState::default();
            search.refresh(&self.history);
            self.search = Some(search);
            return Action::Redraw;
        }

        match key.code {
            KeyCode::Esc => {
                if self.completion.take().is_some() {
                    return Action::Redraw;
                }
                if self.pending_question.take().is_some() {
                    self.push_note("answer dismissed");
                    return Action::Redraw;
                }
                if !self.editor.is_empty() {
                    self.editor.clear();
                    self.history.reset();
                }
                return Action::Redraw;
            }
            KeyCode::PageUp => {
                self.scroll_up(self.page());
                return Action::Redraw;
            }
            KeyCode::PageDown => {
                self.scroll_down(self.page());
                return Action::Redraw;
            }
            KeyCode::Enter if shift || alt => {
                self.editor.newline();
                return Action::Redraw;
            }
            KeyCode::Enter if ctrl => {
                self.editor.newline();
                return Action::Redraw;
            }
            // Ctrl+J is LF on terminals that report it as a char, not Enter.
            KeyCode::Char('j') if ctrl => {
                self.editor.newline();
                return Action::Redraw;
            }
            KeyCode::Enter => return self.enter(),
            KeyCode::Tab => {
                match &mut self.completion {
                    Some(menu) => menu.select_next(),
                    None => {
                        self.completion = completion::completion_for(
                            &self.editor.text(),
                            self.editor.cursor_byte(),
                        )
                    }
                }
                return Action::Redraw;
            }
            KeyCode::BackTab => {
                if let Some(menu) = &mut self.completion {
                    menu.select_prev();
                }
                return Action::Redraw;
            }
            KeyCode::Up => {
                if let Some(menu) = &mut self.completion {
                    menu.select_prev();
                } else if !self.editor.on_first_row() {
                    self.editor.move_up();
                } else if let Some(entry) = self.history.prev(&self.editor.text()) {
                    self.editor.set_text(&entry);
                }
                return Action::Redraw;
            }
            KeyCode::Down => {
                if let Some(menu) = &mut self.completion {
                    menu.select_next();
                } else if !self.editor.on_last_row() {
                    self.editor.move_down();
                } else if let Some(entry) = self.history.next() {
                    self.editor.set_text(&entry);
                }
                return Action::Redraw;
            }
            KeyCode::Left if ctrl => self.editor.word_left(),
            KeyCode::Right if ctrl => self.editor.word_right(),
            KeyCode::Left => self.editor.move_left(),
            KeyCode::Right => self.editor.move_right(),
            KeyCode::Home => self.editor.home(),
            KeyCode::End => self.editor.end(),
            KeyCode::Backspace if ctrl => self.editor.delete_word_back(),
            KeyCode::Backspace => {
                self.editor.backspace();
                self.refresh_completion();
            }
            KeyCode::Delete => {
                self.editor.delete();
                self.refresh_completion();
            }
            KeyCode::Char('k') if ctrl => self.editor.kill_to_end(),
            KeyCode::Char('u') if ctrl => self.editor.kill_before_cursor(),
            KeyCode::Char('w') if ctrl => self.editor.delete_word_back(),
            KeyCode::Char('a') if ctrl => self.editor.home(),
            KeyCode::Char('e') if ctrl => self.editor.end(),
            // `?` on an empty prompt opens help (as the hint bar promises).
            KeyCode::Char('?') if self.editor.is_empty() => self.help = true,
            KeyCode::Char(c) if !ctrl && !alt => {
                self.editor.insert_char(c);
                // Keep a command menu live while the prefix keeps matching.
                self.refresh_completion();
            }
            _ => {}
        }
        Action::Redraw
    }

    /// Recompute an open completion menu after an edit (it closes when the
    /// prefix no longer matches anything).
    fn refresh_completion(&mut self) {
        if self.completion.is_some() {
            self.completion =
                completion::completion_for(&self.editor.text(), self.editor.cursor_byte());
        }
    }

    fn enter(&mut self) -> Action {
        if let Some(menu) = self.completion.clone() {
            let already_exact = menu
                .selected_item()
                .map(|item| item.replacement == self.editor.text())
                .unwrap_or(false);
            if !already_exact {
                let (line, cursor) = completion::apply_completion(
                    &self.editor.text(),
                    self.editor.cursor_byte(),
                    &menu,
                );
                self.editor.set_text(&line);
                let prefix = line[..cursor.min(line.len())].matches('\n').count();
                let col = line[..cursor.min(line.len())]
                    .rsplit('\n')
                    .next()
                    .map(super::editor::char_len)
                    .unwrap_or(0);
                self.editor.set_cursor(prefix, col);
                self.completion = None;
                return Action::Redraw;
            }
            self.completion = None;
        }
        // An open code fence or trailing backslash continues on Enter.
        if crate::chat::input_incomplete(&self.editor.text()) {
            self.editor.newline();
            return Action::Redraw;
        }
        let text = self.editor.take();
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return Action::None;
        }
        self.history.add(&trimmed);
        if !trimmed.contains('\n') {
            if let Some(command) = trimmed.strip_prefix('/') {
                let (name, args) = command.split_once(' ').unwrap_or((command, ""));
                return Action::Slash {
                    name: name.to_string(),
                    args: args.trim().to_string(),
                };
            }
        }
        Action::Submit(trimmed)
    }

    pub fn on_paste(&mut self, text: &str) -> Action {
        let clean = crate::chat::sanitize_input(text);
        self.editor.insert_str(&clean);
        Action::Redraw
    }

    fn on_search_key(&mut self, key: KeyEvent) -> Action {
        let Some(search) = &mut self.search else {
            return Action::None;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.search = None;
            }
            KeyCode::Up => {
                search.selected = search.selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if search.selected + 1 < search.hits.len() {
                    search.selected += 1;
                }
            }
            KeyCode::Enter => {
                if let Some((_, entry)) = search.hits.get(search.selected) {
                    let entry = entry.clone();
                    self.editor.set_text(&entry);
                }
                self.search = None;
            }
            KeyCode::Backspace => {
                search.query.pop();
                search.refresh(&self.history);
            }
            KeyCode::Char(c) if !ctrl => {
                search.query.push(c);
                search.refresh(&self.history);
            }
            _ => {}
        }
        Action::Redraw
    }
}

fn is_ctrl(key: &KeyEvent, c: char) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn app(width: usize, height: usize) -> App {
        App::new(
            AppSetup {
                project: "C:\\work\\proj".to_string(),
                model: "model-x".to_string(),
                backend: "desktop · http://127.0.0.1:4318".to_string(),
                account: "ada@example.test · CLI".to_string(),
                thread: "cli-test".to_string(),
                palette: Palette::PLAIN,
                width,
                height,
            },
            History::new(100),
        )
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
    }

    fn rendered(app: &App) -> String {
        app.visible_transcript(app.height)
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn enter_submits_and_clears_the_prompt() {
        let mut app = app(80, 24);
        type_text(&mut app, "fix the build");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Action::Submit("fix the build".into())
        );
        assert!(app.editor.is_empty());
        assert_eq!(app.history.len(), 1);
    }

    #[test]
    fn shift_enter_inserts_a_newline() {
        let mut app = app(80, 24);
        type_text(&mut app, "one");
        app.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        type_text(&mut app, "two");
        assert_eq!(app.editor.text(), "one\ntwo");
        assert_eq!(app.editor.line_count(), 2);
        // Ctrl+J works where the terminal reports LF as a char.
        app.on_key(ctrl('j'));
        assert_eq!(app.editor.line_count(), 3);
    }

    #[test]
    fn trailing_backslash_continues_instead_of_sending() {
        let mut app = app(80, 24);
        type_text(&mut app, "continue \\");
        assert_eq!(app.on_key(key(KeyCode::Enter)), Action::Redraw);
        assert_eq!(app.editor.line_count(), 2);
    }

    #[test]
    fn slash_command_is_routed_not_submitted_as_a_prompt() {
        let mut app = app(80, 24);
        type_text(&mut app, "/status");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Action::Slash {
                name: "status".into(),
                args: String::new()
            }
        );
        assert!(app.editor.is_empty());
    }

    #[test]
    fn tab_completes_the_selected_command() {
        let mut app = app(80, 24);
        type_text(&mut app, "/he");
        app.on_key(key(KeyCode::Tab));
        assert!(app.completion.is_some());
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.editor.text(), "/help");
        // A second Enter submits the now-exact command.
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            Action::Slash {
                name: "help".into(),
                args: String::new()
            }
        );
    }

    #[test]
    fn history_navigates_with_up_and_down() {
        let mut app = app(80, 24);
        app.history.add("first prompt");
        app.history.add("second prompt");
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.editor.text(), "second prompt");
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.editor.text(), "first prompt");
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.editor.text(), "second prompt");
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.editor.text(), "");
    }

    #[test]
    fn up_moves_within_a_multiline_prompt_before_history() {
        let mut app = app(80, 24);
        app.history.add("old prompt");
        app.editor.set_text("a\nb");
        app.editor.set_cursor(1, 0);
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.editor.cursor(), (0, 0));
        app.on_key(key(KeyCode::Up));
        assert_eq!(app.editor.text(), "old prompt");
    }

    #[test]
    fn ctrl_c_clears_then_exits_on_the_second_press() {
        let mut app = app(80, 24);
        type_text(&mut app, "draft");
        assert_eq!(app.on_key(ctrl('c')), Action::Redraw);
        assert!(app.editor.is_empty());
        assert_eq!(app.on_key(ctrl('c')), Action::Redraw);
        assert!(app.notice.as_deref().unwrap().contains("again to exit"));
        assert_eq!(app.on_key(ctrl('c')), Action::Quit);
    }

    #[test]
    fn ctrl_c_during_a_run_requests_cancel() {
        let mut app = app(80, 24);
        app.start_run(Instant::now());
        assert_eq!(app.on_key(ctrl('c')), Action::Cancel);
    }

    #[test]
    fn ctrl_d_quits_only_when_the_prompt_is_empty() {
        let mut app = app(80, 24);
        type_text(&mut app, "x");
        assert_eq!(app.on_key(ctrl('d')), Action::Redraw);
        app.editor.clear();
        assert_eq!(app.on_key(ctrl('d')), Action::Quit);
        // During a run Ctrl+D detaches (the backend keeps the session), while
        // Ctrl+C still cancels it.
        app.start_run(Instant::now());
        assert_eq!(app.on_key(ctrl('d')), Action::Quit);
        assert_eq!(app.on_key(ctrl('c')), Action::Cancel);
    }

    #[test]
    fn esc_dismisses_completion_then_clears_input() {
        let mut app = app(80, 24);
        type_text(&mut app, "/he");
        app.on_key(key(KeyCode::Tab));
        assert!(app.completion.is_some());
        app.on_key(key(KeyCode::Esc));
        assert!(app.completion.is_none());
        assert_eq!(app.editor.text(), "/he");
        app.on_key(key(KeyCode::Esc));
        assert!(app.editor.is_empty());
    }

    #[test]
    fn help_overlay_opens_and_closes() {
        let mut app = app(80, 24);
        app.on_key(key(KeyCode::F(1)));
        assert!(app.help);
        app.on_key(key(KeyCode::Esc));
        assert!(!app.help);
        // '?' is help only on an empty prompt; otherwise it is text.
        app.on_key(key(KeyCode::Char('?')));
        assert!(app.help);
        app.on_key(key(KeyCode::Esc));
        type_text(&mut app, "why?");
        assert_eq!(app.editor.text(), "why?");
        assert!(!app.help);
    }

    #[test]
    fn search_overlay_filters_and_picks_history() {
        let mut app = app(80, 24);
        app.history.add("fix the build");
        app.history.add("run the tests");
        app.on_key(ctrl('r'));
        type_text(&mut app, "fix");
        let search = app.search.as_ref().expect("search open");
        assert_eq!(search.hits.len(), 1);
        app.on_key(key(KeyCode::Enter));
        assert!(app.search.is_none());
        assert_eq!(app.editor.text(), "fix the build");
    }

    #[test]
    fn streaming_events_build_distinct_rows() {
        let mut app = app(80, 24);
        app.start_run(Instant::now());
        app.on_cli_event(CliEvent::Stream(StreamEvent::Text("# Answer\n\n".into())));
        app.on_cli_event(CliEvent::Stream(StreamEvent::Text(
            "hello **world**\n".into(),
        )));
        app.on_cli_event(CliEvent::Stream(StreamEvent::ToolStart {
            name: "view_file".into(),
            hint: "src/main.rs".into(),
        }));
        app.on_cli_event(CliEvent::Stream(StreamEvent::ToolEnd {
            name: "view_file".into(),
            ok: true,
            error: None,
        }));
        app.on_cli_event(CliEvent::Stream(StreamEvent::Finish {
            summary: String::new(),
        }));
        let text = rendered(&app);
        assert!(text.contains("Answer"), "{text}");
        assert!(text.contains("hello world"), "{text}");
        assert!(text.contains("view_file"), "{text}");
        assert!(text.contains('✓'), "{text}");
        assert!(!text.contains('\u{1b}'), "{text:?}");
    }

    #[test]
    fn ledger_progress_renders_as_a_note_and_keeps_the_phase() {
        let mut app = app(80, 24);
        app.start_run(Instant::now());
        let phase = app.phase.clone();
        app.on_cli_event(CliEvent::Stream(StreamEvent::Ledger(
            crate::client::LedgerProgress {
                open: 1,
                accepted: 2,
                failures: 1,
                ..Default::default()
            },
        )));
        let text = rendered(&app);
        assert!(
            text.contains("ledger · 1 open · 2 accepted · 1 failure"),
            "{text}"
        );
        assert_eq!(app.phase, phase, "progress must not decide the run outcome");
    }

    #[test]
    fn plan_and_approval_render_as_cards() {
        let mut app = app(80, 24);
        app.on_cli_event(CliEvent::Plan {
            plan_id: "p1".into(),
            goal: "ship it".into(),
            steps: vec!["first".into(), "second".into()],
        });
        app.on_cli_event(CliEvent::ToolApproval {
            approval_id: "a1".into(),
            sentence: "Haru wants to run cargo test".into(),
        });
        let text = rendered(&app);
        assert!(text.contains("plan · ship it"), "{text}");
        assert!(text.contains("┌─ plan"), "{text}");
        assert!(text.contains("1. first"), "{text}");
        assert!(text.contains("┌─ approval needed"), "{text}");
        assert!(text.contains("no CLI endpoint"), "{text}");
    }

    #[test]
    fn question_card_and_answer_mode() {
        let mut app = app(80, 24);
        app.push_question(&super::super::demo::question());
        assert!(app.pending_question.is_some());
        let text = rendered(&app);
        assert!(text.contains("┌─ question"), "{text}");
        assert!(text.contains("1) SQLite"), "{text}");
        app.on_key(key(KeyCode::Esc));
        assert!(app.pending_question.is_none());
    }

    #[test]
    fn clearing_the_transcript_leaves_answer_mode() {
        let mut app = app(80, 24);
        app.push_question(&super::super::demo::question());
        assert!(app.pending_question.is_some());
        app.clear_transcript();
        assert!(app.pending_question.is_none());
        assert_eq!(app.transcript.lines(), 0);
    }

    #[test]
    fn demo_answer_accepts_option_numbers_and_clears_the_question() {
        let mut app = app(80, 24);
        app.push_question(&super::super::demo::question());
        let note = app.answer_demo_question("1").expect("option 1 answers");
        assert!(note.contains("SQLite"), "{note}");
        assert!(app.pending_question.is_none());
        assert!(
            app.answer_demo_question("1").is_err(),
            "no question left to answer"
        );
    }

    #[test]
    fn retry_state_counts_down_and_clears() {
        let mut app = app(80, 24);
        app.start_run(Instant::now());
        app.on_cli_event(CliEvent::Stream(StreamEvent::Retry {
            attempt: 2,
            delay_ms: 200,
        }));
        assert_eq!(app.phase, RunPhase::Retrying { attempt: 2 });
        assert!(app.retry_remaining().is_some());
        for _ in 0..5 {
            app.tick(Instant::now());
        }
        assert!(app.retry_remaining().is_none());
    }

    #[test]
    fn resize_rewraps_the_transcript() {
        let mut app = app(80, 24);
        app.push_user(&"word ".repeat(40));
        let wide = app.transcript.lines();
        app.set_size(40, 24);
        let narrow = app.transcript.lines();
        assert!(narrow > wide, "wide {wide} narrow {narrow}");
        for line in app.visible_transcript(200) {
            let width: usize = line
                .spans
                .iter()
                .map(|span| ui::visible_width(span.content.as_ref()))
                .sum();
            assert!(width <= 40, "line wider than 40: {width}");
        }
    }

    #[test]
    fn transcript_is_bounded() {
        let mut app = app(80, 24);
        app.transcript = Transcript::new(20, 4);
        for i in 0..10 {
            app.push_user(&format!("message {i}"));
        }
        assert!(app.transcript.lines() <= 20, "{}", app.transcript.lines());
        assert!(app.transcript.dropped() > 0);
    }

    #[test]
    fn scroll_from_bottom_and_follow() {
        let mut app = app(80, 10);
        for i in 0..20 {
            app.push_user(&format!("line {i}"));
        }
        app.scroll_up(5);
        assert_eq!(app.scroll, 5);
        app.scroll_down(100);
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn demo_runs_to_completion_on_ticks() {
        let mut app = app(90, 30);
        app.start_demo(Instant::now());
        let mut guard = 0;
        while app.demo_active() && guard < 500 {
            app.tick(Instant::now());
            guard += 1;
        }
        assert!(!app.demo_active(), "demo did not finish in {guard} ticks");
        assert!(matches!(app.phase, RunPhase::Done), "{:?}", app.phase);
        assert!(app.pending_question.is_some());
        let text = rendered(&app);
        assert!(text.contains("demo"), "{text}");
    }

    /// 10k lines of token-sized deltas through the real app path (streaming
    /// markdown + bounded transcript + ANSI conversion). Prints throughput;
    /// the bound is generous for CI but catches a pathological regression.
    #[test]
    fn bench_stream_10k_lines() {
        use std::time::Instant as StdInstant;
        let mut app = app(100, 40);
        app.start_run(StdInstant::now());
        let mut doc = String::with_capacity(700_000);
        for i in 0..10_000 {
            doc.push_str(&format!(
                "line {i} streamed **assistant** text with `code` and a list-ish tail end\n"
            ));
        }
        let started = StdInstant::now();
        let mut chunks = 0usize;
        for chunk in doc.as_bytes().chunks(5) {
            let text = std::str::from_utf8(chunk).expect("utf8");
            app.on_cli_event(CliEvent::Stream(StreamEvent::Text(text.to_string())));
            chunks += 1;
        }
        app.on_cli_event(CliEvent::Stream(StreamEvent::Finish {
            summary: String::new(),
        }));
        let elapsed = started.elapsed();
        let secs = elapsed.as_secs_f64();
        let lines = app.transcript.lines();
        eprintln!(
            "BENCH tui 10k lines: {chunks} chunks -> {lines} retained lines, {:?} ({:.0} chunks/s, {:.2} MB/s)",
            elapsed,
            10_000.0 / secs,
            doc.len() as f64 / secs / 1e6
        );
        assert!(lines <= TRANSCRIPT_MAX_LINES, "{lines}");
        let trimmed = app.transcript.last().map(|m| m.trimmed()).unwrap_or(0);
        assert!(
            app.transcript.dropped() > 0 || trimmed > 0,
            "scrollback must evict or trim"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(10),
            "too slow: {elapsed:?}"
        );
    }
}
