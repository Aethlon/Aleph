//! Terminal output: one palette, one set of primitives, one streaming renderer.
//!
//! Design rules (enforced by the tests at the bottom of this file):
//! * Colour is the 16-colour ANSI set, chosen to read on light and dark
//!   terminals without probing a theme. `NO_COLOR`, `TERM=dumb`,
//!   `CLICOLOR=0`, and a non-TTY stdout all degrade to plain text;
//!   `FORCE_COLOR` / `CLICOLOR_FORCE` override the TTY check.
//! * Committed output is append-only. Nothing here ever clears the screen
//!   or moves the cursor up over committed lines, so terminal scrollback
//!   stays intact and copy/selection keeps working. The only in-place
//!   update is the single live status line ([`LiveStatus`]), which is
//!   diff-skipped when unchanged.
//! * Streamed model text is sanitized before it reaches the terminal
//!   ([`sanitize_terminal`]): ANSI/OSC escapes and control characters in
//!   model or tool output can never drive the terminal.
//! * Rendering is line-based and streaming-safe: [`MarkdownStream`] holds
//!   an incomplete final line (and an unterminated table) until more text
//!   arrives, so a token boundary can never split a code fence, a table,
//!   or an inline span into garbage.

use std::collections::VecDeque;
use std::io::{IsTerminal, Write};
use std::time::{Duration, Instant};

use crossterm::terminal;

// ---------------------------------------------------------------- palette

/// Resolved output style. Constructed once from the environment for the
/// interactive CLI; tests construct it directly to stay deterministic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub enabled: bool,
    pub reduced_motion: bool,
}

impl Palette {
    pub const PLAIN: Palette = Palette {
        enabled: false,
        reduced_motion: true,
    };
    pub const COLOUR: Palette = Palette {
        enabled: true,
        reduced_motion: false,
    };
    pub const COLOUR_CALM: Palette = Palette {
        enabled: true,
        reduced_motion: true,
    };

    pub fn new(enabled: bool, reduced_motion: bool) -> Self {
        Self {
            enabled,
            reduced_motion,
        }
    }

    pub fn from_env() -> Self {
        let no_color = std::env::var_os("NO_COLOR").is_some();
        let force = std::env::var_os("FORCE_COLOR").is_some()
            || std::env::var_os("CLICOLOR_FORCE")
                .map(|v| v != "0")
                .unwrap_or(false);
        let clicolor_zero = std::env::var("CLICOLOR").map(|v| v == "0").unwrap_or(false);
        let dumb = std::env::var("TERM").map(|v| v == "dumb").unwrap_or(false);
        let tty = std::io::stdout().is_terminal();
        let reduced_motion = reduced_motion_requested(
            std::env::var_os("HARU_REDUCED_MOTION").is_some(),
            std::env::var_os("NO_MOTION").is_some(),
        );
        Palette {
            enabled: colors_enabled(no_color, force, clicolor_zero, dumb, tty),
            reduced_motion,
        }
    }

    /// Spinner animation runs only while waiting, only on a colour TTY,
    /// and never under reduced motion.
    pub fn spinner_active(&self) -> bool {
        self.enabled && !self.reduced_motion
    }

    fn paint(&self, code: &str, value: &impl std::fmt::Display) -> String {
        if self.enabled {
            format!("\x1b[{code}m{value}\x1b[0m")
        } else {
            value.to_string()
        }
    }

    pub fn accent(&self, value: impl std::fmt::Display) -> String {
        self.paint("36", &value)
    }
    pub fn bold(&self, value: impl std::fmt::Display) -> String {
        self.paint("1", &value)
    }
    pub fn italic(&self, value: impl std::fmt::Display) -> String {
        self.paint("3", &value)
    }
    pub fn dim(&self, value: impl std::fmt::Display) -> String {
        self.paint("90", &value)
    }
    pub fn green(&self, value: impl std::fmt::Display) -> String {
        self.paint("32", &value)
    }
    pub fn yellow(&self, value: impl std::fmt::Display) -> String {
        self.paint("33", &value)
    }
    pub fn red(&self, value: impl std::fmt::Display) -> String {
        self.paint("31", &value)
    }
}

/// Pure colour gate, in precedence order: NO_COLOR wins over everything,
/// then explicit force, then CLICOLOR=0 / TERM=dumb, then the TTY check.
pub fn colors_enabled(
    no_color: bool,
    force: bool,
    clicolor_zero: bool,
    term_dumb: bool,
    is_tty: bool,
) -> bool {
    if no_color {
        return false;
    }
    if force {
        return true;
    }
    if clicolor_zero || term_dumb {
        return false;
    }
    is_tty
}

fn reduced_motion_requested(haru_reduced_motion: bool, no_motion: bool) -> bool {
    haru_reduced_motion || no_motion
}

static PALETTE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();

pub fn palette() -> Palette {
    *PALETTE.get_or_init(Palette::from_env)
}

pub fn accent(value: impl std::fmt::Display) -> String {
    palette().accent(value)
}
pub fn bold(value: impl std::fmt::Display) -> String {
    palette().bold(value)
}
pub fn dim(value: impl std::fmt::Display) -> String {
    palette().dim(value)
}
pub fn green(value: impl std::fmt::Display) -> String {
    palette().green(value)
}
pub fn yellow(value: impl std::fmt::Display) -> String {
    palette().yellow(value)
}
pub fn red(value: impl std::fmt::Display) -> String {
    palette().red(value)
}

// ------------------------------------------------------- terminal hygiene

/// Remove ANSI/OSC escape sequences. Model and tool text is untrusted: an
/// escape in a streamed token must never reach the terminal.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                // CSI: parameter/intermediate bytes until a final byte @-~.
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC: until BEL or ESC \.
                let mut prev_esc = false;
                for n in chars.by_ref() {
                    if n == '\x07' || (prev_esc && n == '\\') {
                        break;
                    }
                    prev_esc = n == '\x1b';
                }
            }
            Some(_) | None => {}
        }
    }
    out
}

/// Strip escapes and every control character except tab/newline. CR is
/// dropped (line splitting treats \n as the terminator; a stray \r would
/// otherwise rewrite the current line).
pub fn sanitize_terminal(text: &str) -> String {
    let stripped = strip_ansi(text);
    let mut out = String::with_capacity(stripped.len());
    for c in stripped.chars() {
        match c {
            '\n' | '\t' => out.push(c),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Expand tabs to spaces at the given tab stop (default 8 columns of
/// *visible* width). Deterministic, so partial-line rendering stays a
/// byte-prefix of the completed line.
pub fn expand_tabs(text: &str, tab_stop: usize) -> String {
    if !text.contains('\t') {
        return text.to_string();
    }
    let stop = tab_stop.max(1);
    let mut out = String::with_capacity(text.len());
    let mut col = 0usize;
    for c in text.chars() {
        match c {
            '\t' => {
                let pad = stop - (col % stop);
                for _ in 0..pad {
                    out.push(' ');
                }
                col += pad;
            }
            '\n' => {
                out.push(c);
                col = 0;
            }
            _ => {
                out.push(c);
                col += char_width(c);
            }
        }
    }
    out
}

// -------------------------------------------------------------- width

/// Visual width of one character, no external tables (the crate must not
/// take a new dependency for this): zero for controls and combining
/// marks, two for East-Asian wide/fullwidth and common emoji ranges,
/// one otherwise. Tab counts as zero here; rendering expands it first.
pub fn char_width(c: char) -> usize {
    let cp = c as u32;
    if cp < 0x20 || (0x7f..0xa0).contains(&cp) {
        return 0;
    }
    if is_zero_width(cp) {
        return 0;
    }
    if is_wide(cp) {
        return 2;
    }
    1
}

fn is_zero_width(cp: u32) -> bool {
    // Combining diacriticals and related blocks, variation selectors,
    // zero-width space/joiners/marks, bidi controls, BOM.
    matches!(cp,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x05BF
        | 0x05C1..=0x05C2 | 0x05C4..=0x05C7 | 0x0610..=0x061A | 0x064B..=0x065F
        | 0x0670 | 0x06D6..=0x06DC | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064
        | 0xFEFF)
}

fn is_wide(cp: u32) -> bool {
    matches!(cp,
        0x1100..=0x115F | 0x2329..=0x232A | 0x2E80..=0x303E | 0x3041..=0x33FF
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F900..=0x1F9FF
        | 0x1FA70..=0x1FAFF | 0x20000..=0x2FFFD | 0x30000..=0x3FFFD)
}

/// Visible width of a string: ANSI escapes count zero, ZWJ sequences
/// count once, a regional-indicator pair (flag) counts two, an emoji
/// skin-tone modifier after a base counts zero.
pub fn visible_width(text: &str) -> usize {
    let mut width = 0usize;
    let mut chars = text.chars().peekable();
    let mut join_next = false;
    let mut regional_run = 0usize;
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip the escape sequence; it occupies no cells.
            match chars.next() {
                Some('[') => {
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    for n in chars.by_ref() {
                        if n == '\x07' {
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let cp = c as u32;
        if cp == 0x200D {
            // ZWJ: the next glyph joins the current one.
            join_next = true;
            continue;
        }
        if (0x1F3FB..=0x1F3FF).contains(&cp) && width > 0 && !join_next {
            // Skin-tone modifier rides on the preceding emoji.
            continue;
        }
        if (0x1F1E6..=0x1F1FF).contains(&cp) {
            regional_run += 1;
            if regional_run % 2 == 1 {
                width += 2;
            }
            join_next = false;
            continue;
        }
        regional_run = 0;
        if join_next {
            join_next = false;
            continue;
        }
        width += char_width(c);
    }
    width
}

/// Plain-text width (input is assumed escape-free).
pub fn str_width(text: &str) -> usize {
    visible_width(text)
}

/// ANSI-aware truncation to at most `max` visible columns, with an
/// ellipsis when anything was cut. Resets styling at the cut when the
/// input carried escapes.
pub fn truncate_visible(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if visible_width(text) <= max {
        return text.to_string();
    }
    let limit = max.saturating_sub(1);
    let mut out = String::with_capacity(text.len());
    let mut used = 0usize;
    let mut chars = text.chars().peekable();
    let mut saw_escape = false;
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            saw_escape = true;
            out.push(c);
            if let Some(&next) = chars.peek() {
                if next == '[' {
                    out.push(chars.next().unwrap());
                    for n in chars.by_ref() {
                        out.push(n);
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
            }
            continue;
        }
        let w = char_width(c);
        if used + w > limit {
            break;
        }
        out.push(c);
        used += w;
    }
    if saw_escape {
        out.push_str("\x1b[0m");
    }
    out.push('…');
    out
}

/// Pad (left/right/centre) to exactly `target` visible columns, truncating
/// first when needed. Used by table rendering.
pub fn pad_visible(text: &str, target: usize, align: Align) -> String {
    let w = visible_width(text);
    if w >= target {
        return truncate_visible(text, target);
    }
    let pad = target - w;
    match align {
        Align::Left => format!("{text}{}", " ".repeat(pad)),
        Align::Right => format!("{}{text}", " ".repeat(pad)),
        Align::Center => {
            let left = pad / 2;
            format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
    Center,
}

// -------------------------------------------------------------- wrapping

/// Word-wrap one logical line to `width` visible columns. ANSI escapes
/// are zero-width and stay attached to their word. Runs of spaces
/// collapse; the line's leading indent is repeated on continuation rows.
/// A word longer than the line is hard-split on character boundaries.
pub fn wrap_line(line: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    // Leading indent (visible spaces/tabs already expanded by callers).
    let indent_len = line.len() - line.trim_start_matches(' ').len();
    let indent = &line[..indent_len.min(line.len())];
    let body = &line[indent_len.min(line.len())..];
    let indent_w = visible_width(indent);
    let avail = width.saturating_sub(indent_w);

    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            cur.push(c);
            if let Some(&next) = chars.peek() {
                if next == '[' {
                    cur.push(chars.next().unwrap());
                    for n in chars.by_ref() {
                        cur.push(n);
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
            }
            continue;
        }
        if c == ' ' {
            if !cur.is_empty() || cur_w > 0 {
                words.push(std::mem::take(&mut cur));
                cur_w = 0;
            }
            continue;
        }
        cur_w += char_width(c);
        cur.push(c);
    }
    if !cur.is_empty() || cur_w > 0 {
        words.push(cur);
    }
    if words.is_empty() {
        return vec![String::new()];
    }

    let mut rows: Vec<String> = Vec::new();
    let mut row = String::new();
    let mut row_w = 0usize;
    for word in words {
        let ww = visible_width(&word);
        if ww > avail {
            // Hard-split the long word across rows.
            if row_w > 0 {
                rows.push(format!("{indent}{row}"));
                row.clear();
            }
            let mut rest = word;
            loop {
                let (text, consumed) = take_visible(&rest, avail.max(1));
                if consumed >= rest.len() {
                    row.push_str(&text);
                    row_w = visible_width(&text);
                    break;
                }
                rows.push(format!("{indent}{text}"));
                rest = rest[consumed..].to_string();
            }
            continue;
        }
        let need = if row_w == 0 { ww } else { row_w + 1 + ww };
        if need <= avail {
            if row_w > 0 {
                row.push(' ');
            }
            row.push_str(&word);
            row_w = need;
        } else {
            rows.push(format!("{indent}{row}"));
            row.clear();
            row.push_str(&word);
            row_w = ww;
        }
    }
    if row_w > 0 || rows.is_empty() {
        rows.push(format!("{indent}{row}"));
    }
    rows
}

/// Split off the longest prefix fitting `max` visible columns. Returns
/// the prefix and the byte index where it ends. Escapes ride along at
/// zero width.
fn take_visible(text: &str, max: usize) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0usize;
    let mut chars = text.char_indices().peekable();
    let mut end = text.len();
    while let Some((idx, c)) = chars.next() {
        if c == '\x1b' {
            out.push(c);
            if let Some(&(_, next)) = chars.peek() {
                if next == '[' {
                    let (_, esc) = chars.next().unwrap();
                    out.push(esc);
                    for (_, n) in chars.by_ref() {
                        out.push(n);
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
            }
            continue;
        }
        let w = char_width(c);
        if used + w > max {
            end = idx;
            break;
        }
        used += w;
        out.push(c);
    }
    if out.len() >= text.len() {
        return (out, text.len());
    }
    (out, end)
}

/// Hard-wrap plain (escape-free, tab-expanded) text: rows are a strict
/// prefix-stable slicing, so appending text only ever extends the last
/// row. Streaming partial-line rendering relies on that property.
pub fn hard_wrap_plain(text: &str, width: usize, first_prefix: &str, rest_prefix: &str) -> String {
    let width = width.max(8);
    let first_avail = width.saturating_sub(visible_width(first_prefix)).max(1);
    let rest_avail = width.saturating_sub(visible_width(rest_prefix)).max(1);
    let mut out = String::with_capacity(text.len() + 8);
    out.push_str(first_prefix);
    let mut col = 0usize;
    let mut avail = first_avail;
    for c in text.chars() {
        let w = char_width(c);
        if w > 0 && col + w > avail {
            out.push('\n');
            out.push_str(rest_prefix);
            col = 0;
            avail = rest_avail;
        }
        out.push(c);
        col += w;
    }
    out
}

// ------------------------------------------------------- frame coalescing

/// Coalesces streamed chunks into frames of at most ~60 fps. A push
/// flushes when the frame interval has elapsed, when the buffer reaches
/// `max_bytes`, or when the caller forces it (tool boundary, finish).
/// All timing is injected (`Instant` arguments) so tests are exact.
#[derive(Debug, Clone)]
pub struct FrameCoalescer {
    interval: Duration,
    max_bytes: usize,
    pending: String,
    last_flush: Option<Instant>,
}

impl FrameCoalescer {
    pub fn new(interval: Duration, max_bytes: usize) -> Self {
        Self {
            interval,
            max_bytes: max_bytes.max(64),
            pending: String::new(),
            last_flush: None,
        }
    }

    /// Production default: 16 ms (~60 fps), 8 KiB ceiling.
    pub fn frame() -> Self {
        Self::new(Duration::from_millis(16), 8192)
    }

    /// Append `chunk`. Returns true when a frame was flushed into the
    /// returned payload of [`FrameCoalescer::take`]-style calls — here,
    /// the caller drains via `flush_if_due`/`force_flush`; `push`
    /// returns whether the buffer just became due for flushing.
    pub fn push(&mut self, chunk: &str, now: Instant) -> bool {
        self.pending.push_str(chunk);
        self.pending.len() >= self.max_bytes || self.due(now)
    }

    pub fn due(&self, now: Instant) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        if self.pending.len() >= self.max_bytes {
            return true;
        }
        match self.last_flush {
            None => true,
            Some(t) => now.duration_since(t) >= self.interval,
        }
    }

    pub fn flush_if_due(&mut self, now: Instant) -> Option<String> {
        if self.due(now) {
            Some(self.take(now))
        } else {
            None
        }
    }

    pub fn force_flush(&mut self, now: Instant) -> Option<String> {
        if self.pending.is_empty() {
            None
        } else {
            Some(self.take(now))
        }
    }

    fn take(&mut self, now: Instant) -> String {
        self.last_flush = Some(now);
        std::mem::take(&mut self.pending)
    }

    pub fn pending(&self) -> &str {
        &self.pending
    }
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

// ---------------------------------------------------------- scrollback

/// Bounded in-memory mirror of emitted lines. Front eviction is O(1)
/// ([`VecDeque`]), so a long stream costs O(1) amortized per line and a
/// fixed amount of memory.
#[derive(Debug, Clone)]
pub struct Scrollback {
    cap: usize,
    lines: VecDeque<String>,
    dropped: u64,
}

pub const MAX_SCROLLBACK_LINES: usize = 2_000;

impl Scrollback {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            lines: VecDeque::new(),
            dropped: 0,
        }
    }

    pub fn with_default_cap() -> Self {
        Self::new(MAX_SCROLLBACK_LINES)
    }

    pub fn push(&mut self, line: impl Into<String>) {
        if self.lines.len() >= self.cap {
            self.lines.pop_front();
            self.dropped += 1;
        }
        self.lines.push_back(line.into());
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
    pub fn cap(&self) -> usize {
        self.cap
    }
    pub fn lines(&self) -> impl Iterator<Item = &String> {
        self.lines.iter()
    }
}

// ------------------------------------------------------------- live line

/// The one in-place element: a single status line below committed
/// output. Pure byte builder (no writer ownership) so the chat printer
/// can interleave it with append-only text in one pending buffer.
///
/// Invariants:
/// * [`LiveStatus::show`] assumes the cursor is at a fresh line start.
/// * [`LiveStatus::suspend`] clears the line and parks the cursor there.
/// * Unchanged text emits nothing (the diff: same line = zero bytes).
/// * In plain mode every method emits nothing.
#[derive(Debug, Clone)]
pub struct LiveStatus {
    palette: Palette,
    shown: Option<String>,
}

impl LiveStatus {
    pub fn new(palette: Palette) -> Self {
        Self {
            palette,
            shown: None,
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }

    /// Display `line` at the current fresh line. Already-shown identical
    /// text costs zero bytes.
    pub fn show(&mut self, line: &str) -> String {
        if !self.palette.enabled {
            return String::new();
        }
        match &self.shown {
            Some(cur) if cur == line => String::new(),
            Some(_) => {
                self.shown = Some(line.to_string());
                format!("\r{line}\x1b[K")
            }
            None => {
                self.shown = Some(line.to_string());
                line.to_string()
            }
        }
    }

    /// Clear the status line before committed text is written.
    pub fn suspend(&mut self) -> String {
        if self.shown.take().is_some() && self.palette.enabled {
            "\r\x1b[K".to_string()
        } else {
            String::new()
        }
    }

    pub fn palette(&self) -> Palette {
        self.palette
    }
}

/// Length of the common byte prefix of `a` and `b`, snapped down to a
/// char boundary in both (used to emit only the new suffix of a
/// partially-rendered line).
pub fn common_prefix_len(a: &str, b: &str) -> usize {
    let mut n = 0usize;
    for (x, y) in a.bytes().zip(b.bytes()) {
        if x != y {
            break;
        }
        n += 1;
    }
    while n > 0 && !a.is_char_boundary(n) {
        n -= 1;
    }
    n
}

// ------------------------------------------------------------- spinner

const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Spinner glyph for `tick`. Reduced motion (or plain output) collapses
/// to a static bullet — animation only ever runs while waiting.
pub fn spinner_glyph(tick: u64, palette: Palette) -> &'static str {
    if palette.spinner_active() {
        SPINNER_FRAMES[(tick % SPINNER_FRAMES.len() as u64) as usize]
    } else {
        "•"
    }
}

pub fn format_elapsed(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

// ----------------------------------------------------------- status line

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunState {
    Idle,
    Running,
    Tool(String),
    /// Waiting on a permission/question gate.
    Waiting,
    Done,
    Failed,
    Stopped,
}

impl RunState {
    pub fn label(&self) -> &str {
        match self {
            RunState::Idle => "idle",
            RunState::Running => "running",
            RunState::Tool(_) => "tool",
            RunState::Waiting => "waiting",
            RunState::Done => "done",
            RunState::Failed => "failed",
            RunState::Stopped => "stopped",
        }
    }
}

/// Quiet one-line status: `model · project · running 12s`. The project
/// is shown by its final path component; the whole line is truncated to
/// the terminal width. Spinner glyph appears only while running, on a
/// colour TTY, without reduced motion.
pub fn status_line(
    model: &str,
    project: &str,
    state: &RunState,
    elapsed: Duration,
    tick: u64,
    width: usize,
    palette: Palette,
) -> String {
    let project = project_base(project);
    let spin = match state {
        RunState::Running | RunState::Tool(_) | RunState::Waiting => {
            format!("{} ", spinner_glyph(tick, palette))
        }
        _ => String::new(),
    };
    let state_text = match state {
        RunState::Tool(name) => format!("tool {name}"),
        _ => state.label().to_string(),
    };
    let mut line = format!(
        "{spin}{} · {} · {} {}",
        model.trim(),
        project,
        state_text,
        format_elapsed(elapsed)
    );
    let max = width.max(8);
    if visible_width(&line) > max {
        line = truncate_visible(&line, max);
    }
    if palette.enabled {
        palette.dim(line)
    } else {
        line
    }
}

/// Final component of a path, tolerating both separators.
pub fn project_base(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim();
    if base.is_empty() {
        trimmed.to_string()
    } else {
        base.to_string()
    }
}

// --------------------------------------------------------------- diff

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Added,
    Removed,
    Hunk,
    FileHeader,
    Context,
    Other,
}

pub fn classify_diff_line(line: &str) -> DiffKind {
    let s = line.strip_suffix('\r').unwrap_or(line);
    if s.starts_with("@@") {
        DiffKind::Hunk
    } else if s.starts_with("diff --git ")
        || s.starts_with("--- ")
        || s.starts_with("+++ ")
        || s.starts_with("index ")
    {
        DiffKind::FileHeader
    } else if let Some(rest) = s.strip_prefix('+') {
        if rest.starts_with('+') {
            DiffKind::FileHeader
        } else {
            DiffKind::Added
        }
    } else if let Some(rest) = s.strip_prefix('-') {
        // A markdown list "- item" must not read as a removal: removals
        // in a real diff are followed by content or end-of-line, and the
        // stream only classifies inside diff context (or fences).
        if rest.starts_with('-') {
            DiffKind::FileHeader
        } else {
            DiffKind::Removed
        }
    } else if s.starts_with(' ') && !s.trim().is_empty() {
        DiffKind::Context
    } else {
        DiffKind::Other
    }
}

/// Colour one unified-diff line. In plain mode this is the identity, so
/// piped output keeps the original +/- text byte-for-byte.
pub fn render_diff_line(line: &str, palette: Palette) -> String {
    if !palette.enabled {
        return line.to_string();
    }
    match classify_diff_line(line) {
        DiffKind::Added => palette.green(line),
        DiffKind::Removed => palette.red(line),
        DiffKind::Hunk => palette.accent(line),
        DiffKind::FileHeader => palette.bold(line),
        DiffKind::Context => palette.dim(line),
        DiffKind::Other => line.to_string(),
    }
}

// ------------------------------------------------------------ markdown

/// Inline rendering for one complete line: bold/italic/code spans become
/// styled (or stripped, in plain mode), links collapse to their text
/// plus the URL when it adds information. Unbalanced markers are left
/// literally — streaming-safe by construction.
pub fn render_inline(text: &str, palette: Palette) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        // Backslash escape of punctuation renders the punctuation.
        if c == '\\' && i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        // Code span.
        if c == '`' {
            if let Some(end) = find_seq(&chars, i + 1, "`", 512) {
                let inner: String = chars[i + 1..end].iter().collect();
                out.push_str(&palette.accent(inner.trim()));
                i = end + 1;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        // Image / link.
        if c == '!' && chars.get(i + 1) == Some(&'[') {
            if let Some((label, _, next)) = parse_link(&chars, i + 1) {
                out.push_str(&label);
                i = next;
                continue;
            }
        }
        if c == '[' {
            if let Some((label, url, next)) = parse_link(&chars, i) {
                out.push_str(&label);
                if !url.is_empty() && url != label {
                    out.push(' ');
                    out.push_str(&palette.dim(format!("<{url}>")));
                }
                i = next;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        // Bold.
        if (c == '*' || c == '_') && chars.get(i + 1) == Some(&c) {
            let marker: String = std::iter::repeat(c).take(2).collect();
            if let Some(end) = find_seq(&chars, i + 2, &marker, 512) {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str(&palette.bold(inner));
                i = end + 2;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        // Strikethrough.
        if c == '~' && chars.get(i + 1) == Some(&'~') {
            if let Some(end) = find_seq(&chars, i + 2, "~~", 512) {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str(&palette.dim(inner));
                i = end + 2;
                continue;
            }
            out.push(c);
            i += 1;
            continue;
        }
        // Italic. Underscore emphasis only at a word boundary so
        // snake_case identifiers survive untouched.
        if c == '*' || (c == '_' && (i == 0 || !chars[i - 1].is_alphanumeric())) {
            let marker = c.to_string();
            if let Some(end) = find_seq(&chars, i + 1, &marker, 256) {
                let inner: String = chars[i + 1..end].iter().collect();
                if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    out.push_str(&palette.italic(inner));
                    i = end + 1;
                    continue;
                }
            }
            out.push(c);
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

fn find_seq(chars: &[char], from: usize, needle: &str, window: usize) -> Option<usize> {
    let needle: Vec<char> = needle.chars().collect();
    if needle.is_empty() || from >= chars.len() {
        return None;
    }
    let limit = (from + window).min(chars.len());
    let mut i = from;
    while i + needle.len() <= limit {
        if chars[i..i + needle.len()] == needle[..] {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Parse `[label](url)` starting at the `[` at `start`. Returns label,
/// url, and the index just past `)`.
fn parse_link(chars: &[char], start: usize) -> Option<(String, String, usize)> {
    let mut i = start + 1;
    let mut label = String::new();
    while i < chars.len() && chars[i] != ']' {
        label.push(chars[i]);
        i += 1;
    }
    if i >= chars.len() || chars.get(i + 1) != Some(&'(') {
        return None;
    }
    i += 2;
    let mut url = String::new();
    while i < chars.len() && chars[i] != ')' {
        url.push(chars[i]);
        i += 1;
    }
    if i >= chars.len() {
        return None;
    }
    Some((
        label,
        url.split_whitespace().next().unwrap_or("").to_string(),
        i + 1,
    ))
}

fn is_thematic_break(line: &str) -> bool {
    let t: String = line.trim().chars().filter(|c| *c != ' ').collect();
    !t.is_empty()
        && t.len() >= 3
        && t.chars().all(|c| c == '-' || c == '*' || c == '_')
        && t.chars().all(|c| c == t.chars().next().unwrap())
}

fn heading_level(line: &str) -> Option<(usize, &str)> {
    let mut level = 0usize;
    for c in line.chars() {
        if c == '#' && level < 7 {
            level += 1;
        } else {
            break;
        }
    }
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    if rest.is_empty() {
        return Some((level, ""));
    }
    if rest.starts_with(' ') {
        Some((level, rest.trim()))
    } else {
        None
    }
}

/// Render one complete (non-fence, non-table) markdown line to display
/// rows. Prose is word-wrapped to `width`; block structure (heading,
/// quote, list) is preserved in a quieter alphabet.
pub fn render_markdown_line(line: &str, width: usize, palette: Palette) -> Vec<String> {
    let width = width.max(8);
    let expanded = expand_tabs(line, 8);
    let trimmed = expanded.trim_end();
    if trimmed.trim().is_empty() {
        return vec![String::new()];
    }
    if is_thematic_break(trimmed) {
        let rule: String = "─".repeat(width.min(48));
        return vec![palette.dim(rule)];
    }
    if let Some((level, text)) = heading_level(trimmed) {
        // Strip a closing ATX run ("## Title ##") but keep a trailing
        // '#' that belongs to the text ("learn C#").
        let text = {
            let t = text.trim_end();
            let hashes = t.len() - t.trim_end_matches('#').len();
            if hashes > 0 && t[..t.len() - hashes].ends_with(' ') {
                t[..t.len() - hashes].trim_end()
            } else {
                t
            }
        };
        let _ = level;
        let rendered = render_inline(text, palette);
        let styled = if palette.enabled {
            palette.bold(rendered)
        } else {
            rendered
        };
        return wrap_line(&styled, width);
    }
    // Blockquote (one │ per level).
    if let Some(rest) = strip_quote_prefix(trimmed) {
        let (levels, body) = rest;
        let bars: String = "│ ".repeat(levels);
        let inner = render_inline(body.trim(), palette);
        let prefix = if palette.enabled {
            palette.dim(bars.trim_end())
        } else {
            bars.trim_end().to_string()
        };
        let joined = format!("{prefix} {inner}");
        return wrap_line(&joined, width);
    }
    // Lists.
    if let Some((marker, body)) = parse_list_item(trimmed) {
        let inner = render_inline(body, palette);
        return wrap_line(&format!("{marker} {inner}"), width);
    }
    let rendered = render_inline(trimmed, palette);
    wrap_line(&rendered, width)
}

fn strip_quote_prefix(line: &str) -> Option<(usize, &str)> {
    let mut rest = line.trim_start();
    // Quotes may be indented; count consecutive '>' markers.
    let mut levels = 0usize;
    loop {
        let t = rest;
        if let Some(after) = t.strip_prefix('>') {
            levels += 1;
            rest = after.strip_prefix(' ').unwrap_or(after);
        } else {
            break;
        }
    }
    if levels == 0 {
        None
    } else {
        Some((levels, rest))
    }
}

/// Parse `- item`, `* item`, `+ item`, `1. item`, `- [ ] task`.
/// Returns the display marker and the body.
fn parse_list_item(line: &str) -> Option<(String, &str)> {
    let t = line.trim_start();
    let indent = line.len() - t.len();
    let pad = " ".repeat(indent.min(8));
    if let Some(rest) = t
        .strip_prefix("- ")
        .or_else(|| t.strip_prefix("* "))
        .or_else(|| t.strip_prefix("+ "))
    {
        if let Some(task) = rest.strip_prefix("[ ] ") {
            return Some((format!("{pad}☐"), task));
        }
        if let Some(task) = rest
            .strip_prefix("[x] ")
            .or_else(|| rest.strip_prefix("[X] "))
        {
            return Some((format!("{pad}☑"), task));
        }
        return Some((format!("{pad}•"), rest));
    }
    // Ordered: digits then '.' or ')' then space.
    let digits: usize = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let after = &t[digits..];
        if let Some(body) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            return Some((format!("{pad}{}.", &t[..digits]), body));
        }
    }
    None
}

// --------------------------------------------------------------- tables

fn split_table_row(line: &str) -> Option<Vec<String>> {
    let t = line.trim();
    if !t.starts_with('|') {
        return None;
    }
    // Require at least one interior separator.
    if t[1..].find('|').is_none() {
        return None;
    }
    let mut cells: Vec<String> = t
        .trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .collect();
    if cells.len() < 2 {
        return None;
    }
    // Drop a trailing empty cell from a dangling final pipe already
    // handled by trim_matches; keep interior empties.
    if cells.last().map(|c| c.is_empty()).unwrap_or(false) && t.ends_with('|') {
        // split produced it only when the row ended '||' — interior, keep.
    }
    if cells.is_empty() {
        cells.push(String::new());
    }
    Some(cells)
}

fn parse_separator_row(cells: &[String]) -> Option<Vec<Align>> {
    let mut out = Vec::with_capacity(cells.len());
    for cell in cells {
        let t = cell.trim();
        if t.is_empty() || !t.chars().all(|c| c == '-' || c == ':' || c == ' ') {
            return None;
        }
        if t.matches('-').count() < 1 {
            return None;
        }
        let left = t.starts_with(':');
        let right = t.ends_with(':');
        out.push(match (left, right) {
            (true, true) => Align::Center,
            (_, true) => Align::Right,
            _ => Align::Left,
        });
    }
    Some(out)
}

/// Render a buffered table (header, alignments, data rows) to aligned
/// rows fitting `width`. Columns shrink widest-first, cells truncate
/// with an ellipsis; the header is bold on colour TTYs.
pub fn render_table(
    header: &[String],
    align: &[Align],
    rows: &[Vec<String>],
    width: usize,
    palette: Palette,
) -> Vec<String> {
    let width = width.max(16);
    let ncols = header.len().max(1);
    let aligns: Vec<Align> = (0..ncols)
        .map(|i| align.get(i).copied().unwrap_or(Align::Left))
        .collect();
    // Natural widths from rendered header + rows.
    let mut widths: Vec<usize> = vec![3; ncols];
    let measure = |cells: &[String], widths: &mut Vec<usize>| {
        for (i, cell) in cells.iter().enumerate().take(ncols) {
            widths[i] = widths[i].max(visible_width(cell)).max(3);
        }
    };
    measure(header, &mut widths);
    for row in rows {
        measure(row, &mut widths);
    }
    // Budget: cells joined by " │ " plus 2-space row indent.
    let budget = |w: &[usize]| -> usize { w.iter().sum::<usize>() + (ncols - 1) * 3 + 2 };
    // Shrink the widest column one step at a time (bounded, simple).
    while budget(&widths) > width {
        let widest = widths
            .iter()
            .enumerate()
            .max_by_key(|(_, w)| *w)
            .map(|(i, _)| i);
        match widest {
            Some(i) if widths[i] > 3 => widths[i] -= 1,
            _ => break,
        }
    }
    let render_row = |cells: &[String], is_header: bool| -> String {
        let mut parts: Vec<String> = Vec::with_capacity(ncols);
        for i in 0..ncols {
            let raw = cells.get(i).cloned().unwrap_or_default();
            let rendered = render_inline(&raw, palette);
            parts.push(pad_visible(&rendered, widths[i], aligns[i]));
        }
        let joined = parts.join(&format!(" {} ", palette.dim("│")));
        if is_header && palette.enabled {
            // Bold the whole row via its visible text: re-wrap joined.
            format!("  {}", palette.bold(strip_ansi(&joined)))
        } else {
            format!("  {joined}")
        }
    };
    let mut out = Vec::with_capacity(rows.len() + 2);
    out.push(render_row(header, true));
    // Separator echoing column widths.
    let sep_parts: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
    out.push(format!(
        "  {}",
        palette.dim(sep_parts.join(&format!(" {} ", "│")))
    ));
    for row in rows {
        out.push(render_row(row, false));
    }
    out
}

// ---------------------------------------------------- streaming markdown

/// Incremental markdown renderer. Feed arbitrary streamed chunks; get
/// back completed display lines. State held across chunks: the partial
/// line, fence state, diff context, and a pending table — so tokens can
/// split anywhere without corrupting structure.
#[derive(Debug, Clone)]
pub struct MarkdownStream {
    palette: Palette,
    width: usize,
    in_fence: bool,
    fence_lang: String,
    fence_is_diff: bool,
    in_diff: bool,
    current: String,
    /// True once part of `current` has been emitted via `take_partial`;
    /// the remainder then renders plain/hard-wrapped (prefix-stable).
    current_plain_locked: bool,
    current_emitted: String,
    table_header: Option<Vec<String>>,
    table_align: Vec<Align>,
    table_rows: Vec<Vec<String>>,
    table_saw_separator: bool,
}

const MAX_BUFFERED_TABLE_ROWS: usize = 64;

impl MarkdownStream {
    pub fn new(palette: Palette, width: usize) -> Self {
        Self {
            palette,
            width: width.max(8),
            in_fence: false,
            fence_lang: String::new(),
            fence_is_diff: false,
            in_diff: false,
            current: String::new(),
            current_plain_locked: false,
            current_emitted: String::new(),
            table_header: None,
            table_align: Vec::new(),
            table_rows: Vec::new(),
            table_saw_separator: false,
        }
    }

    pub fn set_width(&mut self, width: usize) {
        self.width = width.max(8);
    }
    pub fn width(&self) -> usize {
        self.width
    }
    pub fn palette(&self) -> Palette {
        self.palette
    }
    pub fn in_fence(&self) -> bool {
        self.in_fence
    }
    pub fn has_partial(&self) -> bool {
        !self.current.is_empty()
    }

    /// Feed a chunk; returns newly completed display lines.
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<String> {
        let mut out = Vec::new();
        self.current.push_str(chunk);
        loop {
            let Some(nl) = self.current.find('\n') else {
                break;
            };
            let raw_line: String = self.current.drain(..=nl).collect();
            let line = raw_line.trim_end_matches('\n').trim_end_matches('\r');
            let locked = self.current_plain_locked;
            let emitted = std::mem::take(&mut self.current_emitted);
            self.current_plain_locked = false;
            if locked && !emitted.is_empty() {
                // Remainder of a partially-emitted line: plain hard-wrap,
                // emit only the suffix not already on screen.
                let full = self.render_plain_locked_line(line);
                if let Some(suffix) = full.strip_prefix(&emitted) {
                    if !suffix.is_empty() {
                        out.push(suffix.to_string());
                    }
                }
                // If the prefix diverged (width changed mid-line), the
                // already-emitted text stays; drop the mismatched rest
                // rather than duplicating it.
            } else {
                out.extend(self.complete_line(line));
            }
        }
        out
    }

    /// Render the in-progress line for immediate display (plain,
    /// hard-wrapped, prefix-stable). Returns only the not-yet-emitted
    /// suffix. Returns None while a table row is being accumulated
    /// (alignment needs the whole table) or when nothing new exists.
    pub fn take_partial(&mut self) -> Option<String> {
        if self.current.is_empty() {
            return None;
        }
        if self.table_header.is_some() && is_probable_table_row(&self.current) {
            return None;
        }
        if !self.current_plain_locked {
            self.current_plain_locked = true;
        }
        let full = self.render_plain_locked_line(&self.current);
        if full == self.current_emitted {
            return None;
        }
        let suffix = full
            .strip_prefix(self.current_emitted.as_str())
            .map(str::to_string);
        if let Some(suffix) = suffix {
            self.current_emitted = full;
            if suffix.is_empty() {
                None
            } else {
                Some(suffix)
            }
        } else {
            // Diverged (e.g. resize): never re-emit shown text.
            self.current_emitted = full;
            None
        }
    }

    /// Flush everything held: pending table, then the partial line as a
    /// completed line.
    pub fn finish(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(self.flush_table());
        if !self.current.trim().is_empty() || self.current_plain_locked {
            let line = std::mem::take(&mut self.current);
            let locked = self.current_plain_locked;
            let emitted = std::mem::take(&mut self.current_emitted);
            self.current_plain_locked = false;
            if locked && !emitted.is_empty() {
                let full = self.render_plain_locked_line(&line);
                if let Some(suffix) = full.strip_prefix(&emitted) {
                    if !suffix.is_empty() {
                        out.push(suffix.to_string());
                    }
                }
            } else {
                out.extend(self.complete_line(&line));
            }
        } else {
            self.current.clear();
            self.current_plain_locked = false;
            self.current_emitted.clear();
        }
        out
    }

    fn render_plain_locked_line(&self, line: &str) -> String {
        let clean = expand_tabs(&sanitize_terminal(line), 8);
        if self.in_fence {
            let prefix = if self.palette.enabled {
                format!("{} ", self.palette.dim("│"))
            } else {
                "│ ".to_string()
            };
            let plain_prefix = visible_width(&prefix);
            let _ = plain_prefix;
            hard_wrap_plain(&clean, self.width, &prefix, &prefix)
        } else {
            hard_wrap_plain(&clean, self.width, "", "")
        }
    }

    fn complete_line(&mut self, raw: &str) -> Vec<String> {
        let line = expand_tabs(&sanitize_terminal(raw), 8);
        // Fence open/close.
        let trimmed_start = line.trim_start();
        if let Some(rest) = trimmed_start.strip_prefix("```") {
            if self.in_fence {
                self.in_fence = false;
                self.fence_is_diff = false;
                self.fence_lang.clear();
                self.in_diff = false;
                return vec![if self.palette.enabled {
                    self.palette.dim("───".to_string())
                } else {
                    "```".to_string()
                }];
            }
            self.in_fence = true;
            self.fence_lang = rest.trim().to_string();
            self.fence_is_diff = matches!(
                self.fence_lang.to_ascii_lowercase().as_str(),
                "diff" | "patch"
            );
            self.in_diff = self.fence_is_diff;
            return vec![if self.palette.enabled {
                if self.fence_lang.is_empty() {
                    self.palette.dim("─── code".to_string())
                } else {
                    self.palette.dim(format!("─── {}", self.fence_lang))
                }
            } else if self.fence_lang.is_empty() {
                "```".to_string()
            } else {
                format!("```{}", self.fence_lang)
            }];
        }
        if self.in_fence {
            if self.fence_is_diff {
                self.in_diff = true;
                return self.wrap_diff(&line);
            }
            // A fence whose content turns out to be a diff gets diff
            // colours from the first hunk header onward.
            if classify_diff_line(&line) == DiffKind::Hunk || line.starts_with("diff --git ") {
                self.fence_is_diff = true;
                self.in_diff = true;
                return self.wrap_diff(&line);
            }
            if self.fence_is_diff || self.in_diff {
                return self.wrap_diff(&line);
            }
            return self.fence_line(&line);
        }

        // Table accumulation (outside fences).
        if let Some(cells) = split_table_row(&line) {
            if self.table_header.is_none() {
                self.table_header = Some(cells);
                self.table_align.clear();
                self.table_rows.clear();
                self.table_saw_separator = false;
                return Vec::new();
            }
            if !self.table_saw_separator {
                if let Some(aligns) = parse_separator_row(&cells) {
                    self.table_align = aligns;
                    self.table_saw_separator = true;
                    return Vec::new();
                }
                // Header was just prose with pipes: flush as a line and
                // start treating this row as the new candidate header.
                let header = self.table_header.take().unwrap();
                let mut out = render_markdown_line(&header.join(" | "), self.width, self.palette);
                self.table_header = Some(cells);
                out.extend(Vec::new());
                return out;
            }
            self.table_rows.push(cells);
            if self.table_rows.len() >= MAX_BUFFERED_TABLE_ROWS {
                return self.flush_table();
            }
            return Vec::new();
        }
        let mut out = self.flush_table();

        // Diff context outside fences: once a hunk/file header appears,
        // following +/-/context lines are diff-coloured until a blank
        // or prose line ends the block. A lone "- item" list line never
        // enters diff context because entry needs @@/diff --git/index.
        let kind = classify_diff_line(&line);
        if kind == DiffKind::Hunk || line.starts_with("diff --git ") {
            self.in_diff = true;
            out.extend(self.wrap_diff(&line));
            return out;
        }
        if self.in_diff {
            match kind {
                DiffKind::Added | DiffKind::Removed | DiffKind::FileHeader | DiffKind::Context => {
                    out.extend(self.wrap_diff(&line));
                    return out;
                }
                _ => {
                    self.in_diff = false;
                }
            }
        }
        if line.trim().is_empty() {
            self.in_diff = false;
        }
        out.extend(render_markdown_line(&line, self.width, self.palette));
        out
    }

    fn fence_line(&self, line: &str) -> Vec<String> {
        let prefix = if self.palette.enabled {
            format!("{} ", self.palette.dim("│"))
        } else {
            "│ ".to_string()
        };
        hard_wrap_plain(line, self.width, &prefix, &prefix)
            .split('\n')
            .map(str::to_string)
            .collect()
    }

    fn wrap_diff(&self, line: &str) -> Vec<String> {
        wrap_line(&render_diff_line(line, self.palette), self.width)
    }

    fn flush_table(&mut self) -> Vec<String> {
        let Some(header) = self.table_header.take() else {
            return Vec::new();
        };
        let align = std::mem::take(&mut self.table_align);
        let rows = std::mem::take(&mut self.table_rows);
        let saw_sep = self.table_saw_separator;
        self.table_saw_separator = false;
        if !saw_sep {
            // Never became a table: emit the buffered lines as prose.
            let mut out = render_markdown_line(&header.join(" | "), self.width, self.palette);
            for row in rows {
                out.extend(render_markdown_line(
                    &row.join(" | "),
                    self.width,
                    self.palette,
                ));
            }
            return out;
        }
        render_table(&header, &align, &rows, self.width, self.palette)
    }
}

fn is_probable_table_row(line: &str) -> bool {
    split_table_row(line).is_some()
}

/// Convenience one-shot: render a whole document to display lines.
pub fn render_markdown(text: &str, width: usize, palette: Palette) -> Vec<String> {
    let mut stream = MarkdownStream::new(palette, width);
    let mut out = stream.push_chunk(text);
    out.extend(stream.finish());
    out
}

// ----------------------------------------------------------------- cards

/// A quiet bordered card for plans, approvals, and questions:
/// `┌─ title`, `│ body…` (wrapped), `└─` foot. Legible at any width.
pub fn card_lines(title: &str, body: &[String], width: usize, palette: Palette) -> Vec<String> {
    let width = width.max(12);
    let mut out = Vec::new();
    let head = format!("┌─ {title}");
    out.push(if palette.enabled {
        palette.bold(head)
    } else {
        head
    });
    for raw in body {
        if raw.trim().is_empty() {
            out.push(palette.dim("│".to_string()));
            continue;
        }
        for row in wrap_line(&expand_tabs(raw, 8), width.saturating_sub(2)) {
            out.push(format!("{} {row}", palette.dim("│")));
        }
    }
    out.push(palette.dim("└─".to_string()));
    out
}

pub fn plan_card(steps: &[String], width: usize, palette: Palette) -> Vec<String> {
    let body: Vec<String> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {s}", i + 1))
        .collect();
    card_lines("plan", &body, width, palette)
}

pub fn approval_card(action: &str, detail: &str, width: usize, palette: Palette) -> Vec<String> {
    let mut body = vec![action.to_string()];
    if !detail.trim().is_empty() {
        body.push(detail.to_string());
    }
    body.push("approve? [y] yes · [n] no · [e] edit".to_string());
    card_lines("approval needed", &body, width, palette)
}

pub fn question_card(
    question: &str,
    options: &[String],
    width: usize,
    palette: Palette,
) -> Vec<String> {
    let mut body = vec![question.to_string()];
    for (i, opt) in options.iter().enumerate() {
        body.push(format!("{}) {opt}", i + 1));
    }
    card_lines("question", &body, width, palette)
}

/// One-line, discoverable input hint (header and /help share it).
pub fn input_hint(palette: Palette) -> String {
    palette.dim("Tab complete · Ctrl+R search · trailing \\ continues · /help")
}

// --------------------------------------------------------- line helpers

pub fn width() -> usize {
    terminal::size()
        .map(|(w, _)| w as usize)
        .unwrap_or(80)
        .max(40)
}

pub fn rule() -> String {
    dim("─".repeat(width().min(96)))
}

pub fn rule_with(palette: Palette, width: usize) -> String {
    palette.dim("─".repeat(width.min(96)))
}

pub fn key_value(key: &str, value: impl std::fmt::Display) -> String {
    format!("  {}  {}", dim(key), value)
}

pub fn key_value_with(palette: Palette, key: &str, value: impl std::fmt::Display) -> String {
    format!("  {}  {}", palette.dim(key), value)
}

/// Minimal two-line session header. Model and project lead; backend,
/// thread, and the input hint stay quiet on the second line.
pub fn header(model: &str, dir: &str, backend: &str, thread: &str) {
    println!(
        "{}",
        header_text(model, dir, backend, thread, width(), palette())
    );
}

pub fn header_text(
    model: &str,
    dir: &str,
    backend: &str,
    thread: &str,
    width: usize,
    palette: Palette,
) -> String {
    let project = project_base(dir);
    let first = format!(
        "{}  {} · {}",
        palette.accent("◆ haru"),
        model.trim(),
        project
    );
    let second = format!(
        "{} · {} · {}",
        backend.trim(),
        thread.trim(),
        "Tab complete · /help"
    );
    let mut out = format!(
        "{}\n{}\n{}",
        truncate_visible(&first, width),
        palette.dim(truncate_visible(&second, width.saturating_sub(2))),
        palette.dim("─".repeat(width.min(64)))
    );
    // Leading blank line separation is the caller's; keep header tight.
    out = format!("\n{out}\n");
    out
}

pub fn tool_line(name: &str, hint: &str, ok: Option<bool>, palette: Palette) -> String {
    let mark = match ok {
        Some(true) => palette.green("✓"),
        Some(false) => palette.red("✗"),
        None => {
            if palette.spinner_active() {
                palette.accent(spinner_glyph(0, palette))
            } else {
                palette.dim("•")
            }
        }
    };
    if hint.is_empty() {
        format!("  {mark} {}", palette.dim(name))
    } else {
        format!("  {mark} {} {}", palette.dim(name), palette.dim(hint))
    }
}

pub fn tool(name: &str, hint: &str, ok: Option<bool>) {
    println!("{}", tool_line(name, hint, ok, palette()));
}

pub fn note_line(message: &str, palette: Palette) -> String {
    format!("  {} {}", palette.dim("·"), palette.dim(message))
}

pub fn note(message: &str) {
    println!("{}", note_line(message, palette()));
}

pub fn verify_line(ok: bool, detail: &str, palette: Palette) -> String {
    if ok {
        format!(
            "  {} {}",
            palette.green("✓"),
            palette.dim(format!("verification {detail}"))
        )
    } else {
        format!(
            "  {} {}",
            palette.red("!"),
            palette.red(format!("verification failed · {detail}"))
        )
    }
}

pub fn verify(ok: bool, detail: &str) {
    println!("{}", verify_line(ok, detail, palette()));
}

pub fn error_line(message: &str, palette: Palette) -> String {
    format!("  {} {}", palette.red("✗"), palette.red(message))
}

pub fn error(message: &str) {
    println!("{}", error_line(message, palette()));
}

/// Stopped-by-user state, visually distinct from an error.
pub fn stopped_line(palette: Palette) -> String {
    format!("  {} {}", palette.yellow("■"), palette.yellow("stopped"))
}

/// Compact usage text (no indent, no colour): the footer the old
/// `footer()` printed, as data.
pub fn usage_line(turns: u64, tool_calls: u64, tokens: u64, elapsed: Duration) -> String {
    format!(
        "done · {turns} turn{} · {tool_calls} tool{} · {} tokens · {}",
        if turns == 1 { "" } else { "s" },
        if tool_calls == 1 { "" } else { "s" },
        commas(tokens),
        format_elapsed(elapsed)
    )
}

pub fn footer_line(
    turns: u64,
    tool_calls: u64,
    tokens: u64,
    elapsed: Duration,
    palette: Palette,
) -> String {
    format!(
        "  {}",
        palette.dim(usage_line(turns, tool_calls, tokens, elapsed))
    )
}

pub fn footer(turns: u64, tool_calls: u64, tokens: u64, elapsed_ms: u128) {
    println!(
        "{}",
        footer_line(
            turns,
            tool_calls,
            tokens,
            Duration::from_millis(elapsed_ms.min(u64::MAX as u128) as u64),
            palette()
        )
    );
}

pub fn commas(value: u64) -> String {
    let raw = value.to_string();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (index, ch) in raw.chars().enumerate() {
        if index > 0 && (raw.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "••••".to_string();
    }
    let head: String = chars.iter().take(3).collect();
    let tail: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{head}…{tail}")
}

// ------------------------------------------------------------ writer sink

/// Write a batch of rendered text to `sink`, flushing once. Exists so
/// the printer has exactly one write/flush call site per frame — the
/// old code flushed per streamed token.
pub fn write_frame<W: Write>(sink: &mut W, bytes: &str) -> std::io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    sink.write_all(bytes.as_bytes())?;
    sink.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(s: &str) -> String {
        strip_ansi(s)
    }

    // -- palette gating -------------------------------------------------

    #[test]
    fn no_color_wins_over_force_and_tty() {
        assert!(!colors_enabled(true, true, false, false, true));
        assert!(!colors_enabled(true, false, false, false, true));
    }

    #[test]
    fn force_wins_over_non_tty_but_not_no_color() {
        assert!(colors_enabled(false, true, true, true, false));
    }

    #[test]
    fn non_tty_and_dumb_and_clicolor_zero_are_plain() {
        assert!(!colors_enabled(false, false, false, false, false));
        assert!(!colors_enabled(false, false, false, true, true));
        assert!(!colors_enabled(false, false, true, false, true));
        assert!(colors_enabled(false, false, false, false, true));
    }

    #[test]
    fn plain_palette_emits_no_escapes() {
        let p = Palette::PLAIN;
        for s in [
            p.accent("x"),
            p.bold("x"),
            p.dim("x"),
            p.green("x"),
            p.red("x"),
            p.yellow("x"),
            p.italic("x"),
        ] {
            assert_eq!(s, "x");
            assert!(!s.contains('\x1b'));
        }
        let c = Palette::COLOUR;
        assert!(c.accent("x").starts_with("\x1b[36m"));
        assert!(c.dim("x").starts_with("\x1b[90m"));
    }

    // -- sanitize / strip ------------------------------------------------

    #[test]
    fn sanitize_removes_ansi_osc_and_controls() {
        let dirty = "hi \x1b[31mRED\x1b[0m \x1b]8;;http://evil\x07link\x1b]8;;\x07 \x01\x07\tend\n";
        let clean = sanitize_terminal(dirty);
        assert_eq!(clean, "hi RED link \t\tend\n".replace("\t\t", "\t"));
        assert!(!clean.contains('\x1b'));
    }

    #[test]
    fn strip_ansi_keeps_text_and_newlines() {
        assert_eq!(strip_ansi("\x1b[1mab\x1b[0m\ncd"), "ab\ncd");
    }

    // -- width -----------------------------------------------------------

    #[test]
    fn width_ascii_and_wide_and_combining() {
        assert_eq!(visible_width("hello"), 5);
        assert_eq!(visible_width("你好"), 4);
        assert_eq!(visible_width("e\u{301}"), 1); // e + combining acute
        assert_eq!(visible_width("a\u{200D}b"), 1); // ZWJ joins into one glyph
        assert_eq!(
            visible_width("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"),
            2
        ); // family emoji
        assert_eq!(visible_width("\u{1F600}"), 2); // emoji
        assert_eq!(visible_width("\u{1F1FA}\u{1F1F8}"), 2); // flag pair
        assert_eq!(visible_width("\u{1F44B}\u{1F3FD}"), 2); // wave + skin tone
        assert_eq!(visible_width(""), 0);
        assert_eq!(char_width('\t'), 0);
    }

    #[test]
    fn width_ignores_ansi() {
        assert_eq!(visible_width("\x1b[31mred\x1b[0m"), 3);
        assert_eq!(visible_width("\x1b[1m\x1b[36mab\x1b[0m"), 2);
    }

    #[test]
    fn truncate_visible_respects_width_and_ansi() {
        assert_eq!(truncate_visible("hello world", 8), "hello w…");
        assert_eq!(truncate_visible("short", 8), "short");
        let t = truncate_visible("\x1b[31mhello world\x1b[0m", 8);
        assert_eq!(visible_width(&t), 8);
        assert!(t.ends_with('…') || t.contains('…'));
        assert_eq!(truncate_visible("你好世界", 4), "你…");
    }

    #[test]
    fn pad_visible_aligns() {
        assert_eq!(pad_visible("ab", 5, Align::Left), "ab   ");
        assert_eq!(pad_visible("ab", 5, Align::Right), "   ab");
        assert_eq!(pad_visible("ab", 6, Align::Center), "  ab  ");
        assert_eq!(pad_visible("abcdef", 3, Align::Left), "ab…");
    }

    // -- wrapping --------------------------------------------------------

    #[test]
    fn wrap_words_greedily() {
        let rows = wrap_line("one two three four five", 11);
        assert!(rows.iter().all(|r| visible_width(r) <= 11), "{rows:?}");
        assert_eq!(rows.join(" ").split_whitespace().count(), 5);
    }

    #[test]
    fn wrap_hard_splits_long_words() {
        let rows = wrap_line("abcdefghijklmnop", 8);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| visible_width(r) <= 8));
        assert_eq!(rows.concat(), "abcdefghijklmnop");
    }

    #[test]
    fn wrap_preserves_indent_on_continuations() {
        let rows = wrap_line("    alpha beta gamma delta", 14);
        assert!(rows.len() >= 2);
        assert!(rows[1].starts_with("    "), "{rows:?}");
    }

    #[test]
    fn wrap_empty_line_is_one_empty_row() {
        assert_eq!(wrap_line("", 20), vec!["".to_string()]);
        assert_eq!(wrap_line("   ", 20), vec!["".to_string()]);
    }

    #[test]
    fn wrap_is_ansi_aware() {
        let styled = format!("\x1b[1m{}\x1b[0m", "alpha beta gamma");
        let rows = wrap_line(&styled, 12);
        assert!(rows.iter().all(|r| visible_width(r) <= 12), "{rows:?}");
        assert!(plain(&rows.concat()).contains("gamma"));
    }

    #[test]
    fn hard_wrap_plain_is_prefix_stable() {
        let a = hard_wrap_plain("hello wo", 8, "", "");
        let b = hard_wrap_plain("hello world again", 8, "", "");
        assert!(b.starts_with(&a), "{a:?} vs {b:?}");
    }

    #[test]
    fn expand_tabs_aligns_to_stops() {
        assert_eq!(expand_tabs("a\tb", 8), "a       b");
        assert_eq!(expand_tabs("\tx", 8), "        x");
        assert_eq!(expand_tabs("no tabs", 8), "no tabs");
    }

    // -- coalescer -------------------------------------------------------

    #[test]
    fn coalescer_holds_within_frame_and_flushes_after() {
        let mut c = FrameCoalescer::new(Duration::from_millis(16), 8192);
        let t0 = Instant::now();
        // Seed last_flush by observing the first (immediate) flush.
        c.push("seed", t0);
        let _ = c.force_flush(t0);
        assert!(!c.push("x", t0 + Duration::from_millis(1)));
        assert!(!c.push("y", t0 + Duration::from_millis(8)));
        assert!(c.flush_if_due(t0 + Duration::from_millis(8)).is_none());
        let out = c.flush_if_due(t0 + Duration::from_millis(17)).expect("due");
        assert_eq!(out, "xy");
        // Forced flush works mid-frame.
        c.push("z", t0 + Duration::from_millis(18));
        assert_eq!(c.force_flush(t0 + Duration::from_millis(18)).unwrap(), "z");
        assert!(c.force_flush(t0).is_none());
    }

    #[test]
    fn coalescer_flushes_on_size_ceiling() {
        let mut c = FrameCoalescer::new(Duration::from_secs(60), 64);
        let t0 = Instant::now();
        c.push("seed", t0);
        let _ = c.force_flush(t0);
        assert!(!c.push(&"a".repeat(32), t0));
        assert!(c.push(&"b".repeat(40), t0));
    }

    // -- scrollback ------------------------------------------------------

    #[test]
    fn scrollback_is_bounded_and_evicts_oldest() {
        let mut s = Scrollback::new(3);
        for i in 0..7 {
            s.push(format!("line{i}"));
        }
        assert_eq!(s.len(), 3);
        assert_eq!(s.dropped(), 4);
        let kept: Vec<&str> = s.lines().map(String::as_str).collect();
        assert_eq!(kept, vec!["line4", "line5", "line6"]);
    }

    // -- live status -----------------------------------------------------

    #[test]
    fn live_status_diffs_unchanged_text_to_zero_bytes() {
        let mut ls = LiveStatus::new(Palette::COLOUR);
        assert_eq!(ls.show("running 1s"), "running 1s");
        assert_eq!(ls.show("running 1s"), ""); // unchanged: no rewrite
        assert_eq!(ls.show("running 2s"), "\rrunning 2s\x1b[K");
        assert_eq!(ls.suspend(), "\r\x1b[K");
        assert_eq!(ls.suspend(), "");
        assert!(!ls.is_shown());
    }

    #[test]
    fn live_status_plain_emits_nothing() {
        let mut ls = LiveStatus::new(Palette::PLAIN);
        assert_eq!(ls.show("running"), "");
        assert_eq!(ls.suspend(), "");
    }

    #[test]
    fn common_prefix_snaps_to_char_boundary() {
        assert_eq!(common_prefix_len("héllo", "héllo!"), "héllo".len());
        assert_eq!(common_prefix_len("abc", "abd"), 2);
        assert_eq!(common_prefix_len("", "x"), 0);
    }

    // -- spinner / elapsed ----------------------------------------------

    #[test]
    fn spinner_only_animates_on_colour_non_reduced() {
        assert_ne!(
            spinner_glyph(0, Palette::COLOUR),
            spinner_glyph(1, Palette::COLOUR)
        );
        assert_eq!(spinner_glyph(0, Palette::COLOUR_CALM), "•");
        assert_eq!(spinner_glyph(3, Palette::PLAIN), "•");
    }

    #[test]
    fn elapsed_formats_compactly() {
        assert_eq!(format_elapsed(Duration::from_millis(900)), "0s");
        assert_eq!(format_elapsed(Duration::from_secs(9)), "9s");
        assert_eq!(format_elapsed(Duration::from_secs(65)), "1m05s");
        assert_eq!(format_elapsed(Duration::from_secs(3661)), "1h01m");
    }

    // -- status line -----------------------------------------------------

    #[test]
    fn status_line_is_quiet_and_bounded() {
        let line = status_line(
            "deepseek-v4.1",
            "C:\\work\\myproject",
            &RunState::Running,
            Duration::from_secs(12),
            0,
            80,
            Palette::PLAIN,
        );
        assert_eq!(line, "• deepseek-v4.1 · myproject · running 12s");
        let long = status_line(
            "a-very-long-model-name-for-testing",
            "/some/really/long/project/path/here",
            &RunState::Tool("run_command".into()),
            Duration::from_secs(95),
            2,
            30,
            Palette::PLAIN,
        );
        assert!(visible_width(&long) <= 30, "{long}");
        assert!(long.contains("1m35s") || long.ends_with('…'));
    }

    #[test]
    fn status_line_idle_has_no_spinner() {
        let line = status_line(
            "m",
            "/p",
            &RunState::Idle,
            Duration::ZERO,
            0,
            80,
            Palette::COLOUR,
        );
        assert!(!line.contains('⠋'));
        assert!(plain(&line).contains("idle"));
    }

    #[test]
    fn project_base_handles_both_separators() {
        assert_eq!(project_base("C:\\a\\b\\"), "b");
        assert_eq!(project_base("/a/b"), "b");
        assert_eq!(project_base("name"), "name");
        assert_eq!(project_base(""), "");
    }

    // -- diff ------------------------------------------------------------

    #[test]
    fn diff_classification() {
        assert_eq!(classify_diff_line("+added"), DiffKind::Added);
        assert_eq!(classify_diff_line("-removed"), DiffKind::Removed);
        assert_eq!(classify_diff_line("@@ -1,2 +1,3 @@ fn"), DiffKind::Hunk);
        assert_eq!(
            classify_diff_line("diff --git a/x b/x"),
            DiffKind::FileHeader
        );
        assert_eq!(classify_diff_line("--- a/x"), DiffKind::FileHeader);
        assert_eq!(classify_diff_line("+++ b/x"), DiffKind::FileHeader);
        assert_eq!(classify_diff_line(" context"), DiffKind::Context);
        assert_eq!(classify_diff_line("plain prose"), DiffKind::Other);
    }

    #[test]
    fn diff_rendering_colours_and_plain_identity() {
        let c = Palette::COLOUR;
        assert!(render_diff_line("+x", c).starts_with("\x1b[32m"));
        assert!(render_diff_line("-x", c).starts_with("\x1b[31m"));
        assert!(render_diff_line("@@ hunk", c).starts_with("\x1b[36m"));
        assert_eq!(render_diff_line("+x", Palette::PLAIN), "+x");
        assert!(!render_diff_line("+x", Palette::PLAIN).contains('\x1b'));
    }

    // -- inline markdown -------------------------------------------------

    #[test]
    fn inline_strips_markers_in_plain_mode() {
        let p = Palette::PLAIN;
        assert_eq!(render_inline("a **bold** b", p), "a bold b");
        assert_eq!(render_inline("a `code` b", p), "a code b");
        assert_eq!(render_inline("a *soft* b", p), "a soft b");
        assert_eq!(render_inline("a ~~gone~~ b", p), "a gone b");
        assert_eq!(
            render_inline("[docs](https://x.dev)", p),
            "docs <https://x.dev>"
        );
        assert_eq!(render_inline("snake_case_name", p), "snake_case_name");
        assert_eq!(render_inline("unclosed **bold", p), "unclosed **bold");
    }

    #[test]
    fn inline_styles_in_colour_mode() {
        let out = render_inline("a **bold**", Palette::COLOUR);
        assert!(out.contains("\x1b[1m"), "{out:?}");
        assert_eq!(plain(&out), "a bold");
    }

    // -- markdown lines --------------------------------------------------

    #[test]
    fn headings_lists_quotes_and_rules_render() {
        let p = Palette::PLAIN;
        assert_eq!(render_markdown_line("# Title", 40, p), vec!["Title"]);
        assert_eq!(render_markdown_line("###### Deep", 40, p), vec!["Deep"]);
        assert_eq!(
            render_markdown_line("- item one", 40, p),
            vec!["• item one"]
        );
        assert_eq!(render_markdown_line("1. first", 40, p), vec!["1. first"]);
        assert_eq!(render_markdown_line("- [ ] todo", 40, p), vec!["☐ todo"]);
        assert_eq!(render_markdown_line("- [x] done", 40, p), vec!["☑ done"]);
        assert_eq!(render_markdown_line("> quoted", 40, p), vec!["│ quoted"]);
        assert_eq!(render_markdown_line(">> nested", 40, p), vec!["│ │ nested"]);
        let rule = render_markdown_line("----------", 40, p);
        assert!(rule[0].chars().all(|c| c == '─'));
        assert_eq!(render_markdown_line("", 40, p), vec![""]);
        // '#' without space is not a heading.
        assert_eq!(render_markdown_line("#hashtag", 40, p), vec!["#hashtag"]);
    }

    #[test]
    fn long_prose_wraps_to_width() {
        let rows = render_markdown_line(
            "the quick brown fox jumps over the lazy dog repeatedly and happily",
            24,
            Palette::PLAIN,
        );
        assert!(rows.len() > 1);
        assert!(rows.iter().all(|r| visible_width(r) <= 24), "{rows:?}");
    }

    // -- streaming markdown ---------------------------------------------

    #[test]
    fn stream_handles_token_splits_inside_fences() {
        let mut md = MarkdownStream::new(Palette::PLAIN, 80);
        let mut out = Vec::new();
        for chunk in ["``", "`rust\nfn ", "main() {}\n", "`", "``\nafter\n"] {
            out.extend(md.push_chunk(chunk));
        }
        out.extend(md.finish());
        assert!(out.iter().any(|l| l.contains("fn main()")), "{out:?}");
        assert!(out.iter().any(|l| l == "after"));
        assert!(out.iter().any(|l| l.contains("```rust")), "{out:?}");
    }

    #[test]
    fn stream_unclosed_fence_at_finish_still_emits_code() {
        let mut md = MarkdownStream::new(Palette::COLOUR, 80);
        let mut out = md.push_chunk("```\nlet x = 1;\nlet y =");
        out.extend(md.finish());
        assert!(
            out.iter().any(|l| plain(l).contains("let x = 1;")),
            "{out:?}"
        );
        assert!(out.iter().any(|l| plain(l).contains("let y =")), "{out:?}");
    }

    #[test]
    fn stream_diff_fence_gets_diff_colours() {
        let mut md = MarkdownStream::new(Palette::COLOUR, 80);
        let out = md.push_chunk("```diff\n@@ -1 +1 @@\n-old\n+new\n```\n");
        let joined = out.join("\n");
        assert!(joined.contains("\x1b[32m"), "{joined:?}");
        assert!(joined.contains("\x1b[31m"), "{joined:?}");
        assert!(joined.contains("\x1b[36m"), "{joined:?}");
        assert_eq!(plain("+new"), "+new");
    }

    #[test]
    fn stream_detects_diff_outside_fence_after_hunk_header() {
        let mut md = MarkdownStream::new(Palette::PLAIN, 80);
        let out = md.push_chunk("@@ -1,2 +1,2 @@\n-old line\n+new line\n\nprose - not a diff\n");
        assert_eq!(out[1], "-old line");
        assert_eq!(out[2], "+new line");
        assert_eq!(out[4], "prose - not a diff");
    }

    #[test]
    fn stream_sanitizes_model_escapes() {
        let mut md = MarkdownStream::new(Palette::COLOUR, 80);
        let out = md.push_chunk("evil \x1b[31mred\x1b[0m text\n");
        assert!(out.iter().all(|l| !l.contains("31m")), "{out:?}");
        assert!(plain(&out.join("\n")).contains("evil red text"));
    }

    #[test]
    fn stream_partial_flush_is_prefix_stable_suffix_only() {
        let mut md = MarkdownStream::new(Palette::PLAIN, 20);
        assert!(md.push_chunk("hello wor").is_empty());
        let p1 = md.take_partial().expect("partial");
        assert_eq!(p1, "hello wor");
        // Nothing new yet.
        assert!(md.take_partial().is_none());
        md.push_chunk("ld again");
        let p2 = md.take_partial().expect("more partial");
        assert_eq!(p2, "ld again"); // only the new suffix
        let rest = md.finish();
        assert!(rest.is_empty(), "{rest:?}");
    }

    #[test]
    fn stream_partial_inside_fence_keeps_bar() {
        let mut md = MarkdownStream::new(Palette::PLAIN, 80);
        md.push_chunk("```\ncode line");
        let p = md.take_partial().expect("partial fence line");
        assert!(p.contains("code line"), "{p:?}");
        let rest = md.finish();
        // Remainder after the emitted partial must not duplicate it.
        assert!(rest.iter().all(|l| !l.contains("code code")), "{rest:?}");
    }

    #[test]
    fn stream_holds_table_until_it_closes_then_aligns() {
        let mut md = MarkdownStream::new(Palette::PLAIN, 60);
        assert!(md.push_chunk("| name | val |\n").is_empty());
        assert!(md.push_chunk("|---|---|\n").is_empty());
        assert!(md.push_chunk("| alpha | 1 |\n").is_empty());
        let out = md.push_chunk("after\n");
        assert!(
            out.iter().any(|l| l.contains("alpha") && l.contains('│')),
            "{out:?}"
        );
        assert!(out.iter().any(|l| l == "after"));
        // Header bold only in colour mode; plain stays clean.
        assert!(out.iter().all(|l| !l.contains('\x1b')), "{out:?}");
    }

    #[test]
    fn table_columns_shrink_to_fit_narrow_widths() {
        let rows = render_table(
            &["identifier".into(), "a very long description here".into()],
            &[Align::Left, Align::Left],
            &[vec!["x".into(), "y".into()]],
            24,
            Palette::PLAIN,
        );
        assert!(rows.iter().all(|r| visible_width(r) <= 24), "{rows:?}");
        assert!(rows[0].contains('…'));
    }

    #[test]
    fn table_alignment_modes() {
        let rows = render_table(
            &["l".into(), "r".into(), "c".into()],
            &[Align::Left, Align::Right, Align::Center],
            &[vec!["aa".into(), "bb".into(), "cc".into()]],
            40,
            Palette::PLAIN,
        );
        assert!(rows[2].contains("aa"), "{rows:?}");
        assert!(rows[2].contains("bb"));
    }

    #[test]
    fn fake_table_without_separator_renders_as_prose() {
        let out = render_markdown("| a | b |\nnot a separator\n", 60, Palette::PLAIN);
        let joined = out.join("\n");
        assert!(
            joined.contains("a | b") || joined.contains('│'),
            "{joined:?}"
        );
    }

    // -- cards / header / lines ------------------------------------------

    #[test]
    fn cards_render_bordered_and_wrapped() {
        let plan = plan_card(
            &["first step".into(), "second step".into()],
            30,
            Palette::PLAIN,
        );
        assert!(plan[0].contains("plan"));
        assert!(plan.iter().any(|l| l.contains("1. first step")));
        assert!(plan.last().unwrap().contains('└'));
        assert!(plan.iter().all(|l| visible_width(l) <= 30), "{plan:?}");

        let approval = approval_card("run: rm -rf build", "deletes build/", 40, Palette::PLAIN);
        assert!(approval.iter().any(|l| l.contains("approval needed")));
        assert!(approval.iter().any(|l| l.contains("[y]")));

        let q = question_card(
            "Which env?",
            &["dev".into(), "prod".into()],
            40,
            Palette::PLAIN,
        );
        assert!(q.iter().any(|l| l.contains("1) dev")));
        assert!(q.iter().any(|l| l.contains("2) prod")));
    }

    #[test]
    fn header_is_two_quiet_lines() {
        let h = header_text(
            "model-x",
            "C:\\work\\proj",
            "desktop · http://127.0.0.1:4318",
            "cli-abc",
            100,
            Palette::PLAIN,
        );
        assert!(h.contains("◆ haru"));
        assert!(h.contains("model-x"));
        assert!(h.contains("proj"));
        assert!(h.contains("/help"));
        // Exactly: blank, line1, line2, rule, blank.
        assert_eq!(h.lines().count(), 4);
    }

    #[test]
    fn usage_and_footer_lines() {
        assert_eq!(
            usage_line(1, 1, 4096, Duration::from_secs(65)),
            "done · 1 turn · 1 tool · 4,096 tokens · 1m05s"
        );
        assert_eq!(commas(0), "0");
        assert_eq!(commas(1_234_567), "1,234,567");
        let f = footer_line(2, 0, 0, Duration::from_secs(3), Palette::PLAIN);
        assert_eq!(f, "  done · 2 turns · 0 tools · 0 tokens · 3s");
    }

    #[test]
    fn tool_and_error_lines_are_distinct() {
        let p = Palette::PLAIN;
        assert!(tool_line("read", "src/main.rs", None, p).contains("read"));
        assert!(tool_line("read", "", Some(true), p).contains('✓'));
        assert!(tool_line("read", "", Some(false), p).contains('✗'));
        assert!(error_line("boom", p).contains('✗'));
        assert!(stopped_line(p).contains("stopped"));
        assert!(stopped_line(p).contains('■'));
        assert!(verify_line(true, "green", p).contains("verification green"));
        assert!(verify_line(false, "cycle 2", p).contains("verification failed"));
        assert!(note_line("hi", p).contains("hi"));
    }

    #[test]
    fn mask_key_regressions() {
        assert_eq!(mask_key("short"), "••••");
        assert_eq!(mask_key("abcdefghij"), "abc…ghij");
    }

    #[test]
    fn input_hint_is_plain_safe() {
        assert!(!input_hint(Palette::PLAIN).contains('\x1b'));
        assert!(input_hint(Palette::PLAIN).contains("/help"));
    }

    /// 10k-line streamed benchmark through the real renderer: chunks of
    /// a few bytes (LLM-token sized), coalesced frames, counting flush.
    /// Prints measured throughput; the bound is generous so slow CI
    /// machines pass while still catching pathological regressions.
    #[test]
    fn bench_stream_10k_lines() {
        use std::time::Instant as StdInstant;
        struct CountingSink {
            bytes: usize,
            flushes: usize,
        }
        impl Write for CountingSink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.bytes += buf.len();
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.flushes += 1;
                Ok(())
            }
        }

        let mut doc = String::with_capacity(600_000);
        for i in 0..10_000 {
            doc.push_str(&format!(
                "line {i} streamed **assistant** text with `code` and a list-ish tail end\n"
            ));
        }
        let mut md = MarkdownStream::new(Palette::PLAIN, 80);
        let mut coalescer = FrameCoalescer::new(Duration::from_millis(16), 8192);
        let mut sink = CountingSink {
            bytes: 0,
            flushes: 0,
        };
        let mut scrollback = Scrollback::with_default_cap();
        let started = StdInstant::now();
        let mut chunks = 0usize;
        for chunk in doc.as_bytes().chunks(5) {
            chunks += 1;
            let text = std::str::from_utf8(chunk).unwrap();
            for line in md.push_chunk(text) {
                scrollback.push(line.clone());
                coalescer.push(&line, started);
                coalescer.push("\n", started);
            }
            if let Some(frame) = coalescer.flush_if_due(StdInstant::now()) {
                write_frame(&mut sink, &frame).unwrap();
            }
        }
        for line in md.finish() {
            coalescer.push(&line, started);
            coalescer.push("\n", started);
        }
        if let Some(frame) = coalescer.force_flush(StdInstant::now()) {
            write_frame(&mut sink, &frame).unwrap();
        }
        let elapsed = started.elapsed();
        let secs = elapsed.as_secs_f64();
        eprintln!(
            "BENCH 10k lines: {} chunks -> {} bytes, {} sink flushes, {:?} ({:.0} lines/s, {:.2} MB/s)",
            chunks,
            sink.bytes,
            sink.flushes,
            elapsed,
            10_000.0 / secs,
            sink.bytes as f64 / secs / 1e6
        );
        assert!(sink.bytes > 500_000, "rendered output suspiciously small");
        assert_eq!(scrollback.dropped() + scrollback.len() as u64, 10_000);
        // Coalescing: sink flushes must be a tiny fraction of chunks.
        assert!(
            sink.flushes * 100 < chunks,
            "flushes {} vs chunks {}",
            sink.flushes,
            chunks
        );
        assert!(
            elapsed < Duration::from_secs(10),
            "10k-line stream too slow: {elapsed:?}"
        );
    }
}
