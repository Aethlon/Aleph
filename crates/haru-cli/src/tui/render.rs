//! ratatui rendering for the agent window.
//!
//! `render` is a pure function of [`App`] and the frame area: the same call
//! drives the real terminal and the `TestBackend` snapshots in the tests, so a
//! layout regression fails a test instead of surprising a user.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::ui::{self, Palette};

use super::app::{App, RunPhase};

/// Chrome colours derived from one palette switch: with colour off every
/// style is the terminal default (same output in a mono terminal).
#[derive(Clone, Copy)]
struct Chrome {
    accent: Style,
    bold: Style,
    dim: Style,
    green: Style,
    red: Style,
    yellow: Style,
    text: Style,
    selected: Style,
}

impl Chrome {
    fn new(palette: Palette) -> Self {
        if !palette.enabled {
            return Self {
                accent: Style::default(),
                bold: Style::default().add_modifier(Modifier::BOLD),
                dim: Style::default(),
                green: Style::default(),
                red: Style::default(),
                yellow: Style::default(),
                text: Style::default(),
                selected: Style::default().add_modifier(Modifier::REVERSED),
            };
        }
        Self {
            accent: Style::default().fg(Color::Cyan),
            bold: Style::default().add_modifier(Modifier::BOLD),
            dim: Style::default().fg(Color::DarkGray),
            green: Style::default().fg(Color::Green),
            red: Style::default().fg(Color::Red),
            yellow: Style::default().fg(Color::Yellow),
            text: Style::default(),
            selected: Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        }
    }
}

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.size();
    let completion_height = completion_height(app);
    let input_height = input_height(app);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(completion_height),
            Constraint::Length(input_height),
            Constraint::Length(1),
        ])
        .split(area);

    render_header(frame, app, chunks[0]);
    render_rule(frame, app, chunks[1]);
    render_transcript(frame, app, chunks[2]);
    if completion_height > 0 {
        render_completion(frame, app, chunks[3]);
    }
    let cursor = render_input(frame, app, chunks[4]);
    render_hints(frame, app, chunks[5]);
    if app.help {
        render_help(frame, app, area);
    }
    if app.search.is_some() {
        render_search(frame, app, area);
    }
    if let Some((x, y)) = cursor {
        if !app.help && app.search.is_none() {
            frame.set_cursor(x, y);
        }
    }
}

fn input_height(app: &App) -> u16 {
    (app.editor.line_count().clamp(1, 6) + 2) as u16
}

fn completion_height(app: &App) -> u16 {
    match &app.completion {
        Some(menu) if !menu.items.is_empty() => (menu.items.len().min(6) + 2) as u16,
        _ => 0,
    }
}

fn phase_style(phase: &RunPhase, chrome: Chrome) -> (String, Style) {
    match phase {
        RunPhase::Idle => ("idle".to_string(), chrome.dim),
        RunPhase::Waiting => ("waiting".to_string(), chrome.yellow),
        RunPhase::Streaming => ("streaming".to_string(), chrome.green),
        RunPhase::Tool(name) => (format!("tool {name}"), chrome.accent),
        RunPhase::Retrying { attempt } => (format!("retrying · attempt {attempt}"), chrome.yellow),
        RunPhase::Done => ("done".to_string(), chrome.green),
        RunPhase::Failed => ("failed".to_string(), chrome.red),
        RunPhase::Stopped => ("stopped".to_string(), chrome.yellow),
    }
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let chrome = Chrome::new(app.palette);
    let (state, state_style) = phase_style(&app.phase, chrome);
    let mut spans = vec![
        Span::styled("◆ haru", chrome.accent.add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(ui::project_base(&app.project), chrome.bold),
        Span::styled(" · ", chrome.dim),
        Span::styled(app.model.clone(), chrome.text),
        Span::styled(" · ", chrome.dim),
    ];
    if app.phase.active() {
        spans.push(Span::styled(
            format!("{} ", ui::spinner_glyph(app.tick, app.palette)),
            chrome.accent,
        ));
    }
    spans.push(Span::styled(state, state_style));
    if let Some(remaining) = app.retry_remaining() {
        spans.push(Span::styled(
            format!(" {}s", remaining.as_secs().max(1)),
            chrome.dim,
        ));
    }
    spans.push(Span::styled(
        format!(" · {}", ui::format_elapsed(app.elapsed)),
        chrome.dim,
    ));
    if app.scroll > 0 {
        spans.push(Span::styled(" · scrolled", chrome.yellow));
    }
    if app.transcript.dropped() > 0 {
        spans.push(Span::styled(
            format!(" · {} hidden", app.transcript.dropped()),
            chrome.dim,
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_rule(frame: &mut Frame, app: &App, area: Rect) {
    let chrome = Chrome::new(app.palette);
    let rule = "─".repeat(area.width as usize);
    frame.render_widget(Paragraph::new(Span::styled(rule, chrome.dim)), area);
}

fn render_transcript(frame: &mut Frame, app: &App, area: Rect) {
    let height = area.height as usize;
    let lines = app.visible_transcript(height);
    if lines.is_empty() {
        let chrome = Chrome::new(app.palette);
        let mut welcome = vec![
            Line::from(vec![
                Span::styled("◆ haru", chrome.accent.add_modifier(Modifier::BOLD)),
                Span::styled("  terminal agent window", chrome.dim),
            ]),
            Line::default(),
            Line::from(vec![
                Span::styled("project  ", chrome.dim),
                Span::styled(ui::project_base(&app.project), chrome.text),
                Span::styled("   model  ", chrome.dim),
                Span::styled(app.model.clone(), chrome.text),
            ]),
            Line::from(vec![
                Span::styled("backend  ", chrome.dim),
                Span::styled(app.backend.clone(), chrome.dim),
            ]),
            Line::from(vec![
                Span::styled("account  ", chrome.dim),
                Span::styled(app.account.clone(), chrome.text),
            ]),
        ];
        if app.model == "desktop default" {
            welcome.push(Line::from(vec![
                Span::styled("provider  ", chrome.dim),
                Span::styled(
                    "Aleph desktop's configured provider · haru connect pins one",
                    chrome.dim,
                ),
            ]));
        }
        welcome.push(Line::default());
        welcome.push(Line::from(Span::styled(
            "type a prompt and press enter · / for commands · ? for help",
            chrome.dim,
        )));
        frame.render_widget(Paragraph::new(Text::from(welcome)), area);
        return;
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), area);
}

fn render_completion(frame: &mut Frame, app: &App, area: Rect) {
    let chrome = Chrome::new(app.palette);
    let Some(menu) = &app.completion else {
        return;
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(chrome.dim)
        .title(Span::styled(" complete ", chrome.dim));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows: Vec<Line> = menu
        .items
        .iter()
        .enumerate()
        .take(inner.height as usize)
        .map(|(index, _)| {
            let text = menu.row(index);
            let text = ui::truncate_visible(&text, inner.width as usize);
            if index == menu.selected {
                Line::from(Span::styled(format!("▸ {text}"), chrome.selected))
            } else {
                Line::from(Span::styled(format!("  {text}"), chrome.text))
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(Text::from(rows)), inner);
}

fn render_input(frame: &mut Frame, app: &App, area: Rect) -> Option<(u16, u16)> {
    let chrome = Chrome::new(app.palette);
    let answer_mode = app.pending_question.is_some();
    let (title, title_style) = if answer_mode {
        (" answer ", chrome.yellow)
    } else {
        (" prompt ", chrome.dim)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if answer_mode {
            chrome.yellow
        } else {
            chrome.dim
        })
        .title(Span::styled(title, title_style));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = inner.height as usize;
    if rows == 0 || inner.width == 0 {
        return None;
    }
    let (cursor_row, cursor_col) = app.editor.cursor();
    let offset = if cursor_row >= rows {
        cursor_row + 1 - rows
    } else {
        0
    };
    let mut lines: Vec<Line> = Vec::new();
    let mut cursor_at = None;
    for row in 0..rows {
        let index = offset + row;
        if index >= app.editor.line_count() {
            break;
        }
        let raw = app.editor.line(index);
        let is_cursor = index == cursor_row;
        let cursor_display = super::editor::display_col(raw, cursor_col);
        let hscroll = if is_cursor {
            cursor_display.saturating_sub((inner.width as usize).saturating_sub(2))
        } else {
            0
        };
        if is_cursor {
            cursor_at = Some((
                inner.x + (cursor_display.saturating_sub(hscroll)) as u16,
                inner.y + row as u16,
            ));
        }
        lines.push(Line::from(editor_spans(
            raw,
            if is_cursor { Some(cursor_col) } else { None },
            hscroll,
            inner.width as usize,
        )));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
    cursor_at.map(|(x, y)| {
        (
            x.min(inner.x + inner.width.saturating_sub(1)),
            y.min(inner.y + inner.height.saturating_sub(1)),
        )
    })
}

/// One editor row, horizontally scrolled, with the cursor cell reversed.
fn editor_spans(
    line: &str,
    cursor: Option<usize>,
    hscroll: usize,
    width: usize,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut text = String::new();
    let mut col = 0usize;
    let mut shown = 0usize;
    for (index, c) in line.chars().enumerate() {
        let w = ui::char_width(c);
        let start = col;
        col += w;
        if start < hscroll {
            continue;
        }
        if shown >= width {
            break;
        }
        if cursor == Some(index) {
            if !text.is_empty() {
                spans.push(Span::raw(std::mem::take(&mut text)));
            }
            spans.push(Span::styled(
                c.to_string(),
                Style::default().add_modifier(Modifier::REVERSED),
            ));
            shown += w.max(1);
        } else {
            text.push(c);
            shown += w;
        }
    }
    if !text.is_empty() {
        spans.push(Span::raw(text));
    }
    if cursor == Some(line.chars().count()) {
        spans.push(Span::styled(
            " ",
            Style::default().add_modifier(Modifier::REVERSED),
        ));
    }
    spans
}

fn hints(app: &App) -> String {
    if app.help {
        return "esc  close help".to_string();
    }
    if app.search.is_some() {
        return "enter  pick · ↑↓  select · esc  close".to_string();
    }
    if app.completion.is_some() {
        return "tab/enter  complete · ↑↓  select · esc  dismiss".to_string();
    }
    if app.running() {
        return "ctrl+c  stop · ctrl+d  detach (keeps running) · type to queue the next prompt · pgup/pgdn  scroll".to_string();
    }
    if app.pending_question.is_some() {
        return "enter  send answer · esc  dismiss".to_string();
    }
    "enter  send · shift+enter  newline · /  commands · ctrl+r  history · ?  help · ctrl+d  quit"
        .to_string()
}

fn render_hints(frame: &mut Frame, app: &App, area: Rect) {
    let chrome = Chrome::new(app.palette);
    let mut text = hints(app);
    if let Some(notice) = &app.notice {
        text = format!("{notice}  ·  {text}");
    }
    let text = ui::truncate_visible(&text, area.width as usize);
    frame.render_widget(Paragraph::new(Span::styled(text, chrome.dim)), area);
}

fn render_help(frame: &mut Frame, app: &App, area: Rect) {
    let chrome = Chrome::new(app.palette);
    let popup = centered_rect(76, 80, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(chrome.accent)
        .title(Span::styled(" keys · commands ", chrome.accent));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(inner);

    let key_rows: Vec<Line> = [
        ("enter", "send · complete the menu"),
        ("shift+enter", "newline"),
        ("tab", "complete / command or path"),
        ("↑ / ↓", "history, menu, or cursor"),
        ("ctrl+r", "search history"),
        ("pageup/pagedn", "scroll the transcript"),
        ("ctrl+c", "stop run · clear · twice exits"),
        ("ctrl+d", "quit"),
        ("ctrl+o / f1", "toggle this help"),
        ("esc", "close / clear"),
        ("ctrl+l", "clear the transcript"),
    ]
    .iter()
    .map(|(key, detail)| {
        Line::from(vec![
            Span::styled(format!("{key:<14}"), chrome.accent),
            Span::styled(*detail, chrome.dim),
        ])
    })
    .collect();

    let command_rows: Vec<Line> = [
        ("/help", "this help"),
        ("/new", "start a new thread"),
        ("/dir <path>", "change the project"),
        ("/model <id>", "pin a model"),
        ("/login", "sign in to your Aleph account"),
        ("/status", "backend, project, thread"),
        ("/search <text>", "search history"),
        ("/answer [text]", "answer a pending question"),
        ("/clear", "clear the transcript"),
        ("/exit", "quit"),
    ]
    .iter()
    .map(|(command, detail)| {
        Line::from(vec![
            Span::styled(format!("{command:<16}"), chrome.accent),
            Span::styled(*detail, chrome.dim),
        ])
    })
    .collect();

    frame.render_widget(Paragraph::new(Text::from(key_rows)), columns[0]);
    frame.render_widget(Paragraph::new(Text::from(command_rows)), columns[1]);
}

fn render_search(frame: &mut Frame, app: &App, area: Rect) {
    let chrome = Chrome::new(app.palette);
    let Some(search) = &app.search else {
        return;
    };
    let popup = centered_rect(70, 50, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(chrome.accent)
        .title(Span::styled(" history search ", chrome.accent));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    if inner.height == 0 {
        return;
    }
    let mut lines = vec![
        Line::from(vec![
            Span::styled("search  ", chrome.dim),
            Span::styled(search.query.clone(), chrome.bold),
            Span::styled("▏", chrome.accent),
        ]),
        Line::default(),
    ];
    for (index, (_, entry)) in search
        .hits
        .iter()
        .take(inner.height as usize - 2)
        .enumerate()
    {
        let text = ui::truncate_visible(entry, inner.width as usize);
        if index == search.selected {
            lines.push(Line::from(Span::styled(
                format!("▸ {text}"),
                chrome.selected,
            )));
        } else {
            lines.push(Line::from(Span::styled(format!("  {text}"), chrome.dim)));
        }
    }
    if search.hits.is_empty() {
        lines.push(Line::from(Span::styled("no matches", chrome.dim)));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

/// Render an app into an in-memory terminal and return the screen as text,
/// every row right-trimmed and every ANSI escape stripped (TestBackend holds
/// styled cells, but the snapshot contract stays plain text).
#[cfg(test)]
pub fn render_to_string(app: &App, width: u16, height: u16) -> String {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| render(frame, app))
        .expect("draw snapshot");
    let buffer = terminal.backend().buffer();
    let mut rows = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buffer.get(x, y).symbol());
        }
        rows.push(ui::strip_ansi(row.trim_end()));
    }
    while rows.last().map(|row| row.is_empty()).unwrap_or(false) {
        rows.pop();
    }
    rows.join("\n")
}

/// Snapshot text with row numbers stripped: any line wider than the terminal
/// would have been clipped by ratatui, so width regressions show as overflow in
/// the editor/transcript tests instead.
#[cfg(test)]
pub fn max_line_width(snapshot: &str) -> usize {
    snapshot.lines().map(ui::visible_width).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{CliEvent, StreamEvent};
    use crate::tui::app::AppSetup;
    use crate::tui::editor::History;
    use std::time::Instant;

    fn app(width: usize, height: usize) -> App {
        App::new(
            AppSetup {
                project: "C:\\work\\proj".to_string(),
                model: "deepseek-v4.1-flash".to_string(),
                backend: "desktop · http://127.0.0.1:4318".to_string(),
                account: "ada@example.test · CLI".to_string(),
                thread: "cli-abc".to_string(),
                palette: Palette::PLAIN,
                width,
                height,
            },
            History::new(100),
        )
    }

    #[test]
    fn empty_state_shows_header_input_and_hints() {
        let app = app(80, 24);
        let snapshot = render_to_string(&app, 80, 24);
        assert!(snapshot.contains("◆ haru"), "{snapshot}");
        assert!(
            snapshot.contains("proj · deepseek-v4.1-flash · idle · 0s"),
            "{snapshot}"
        );
        assert!(snapshot.contains("prompt"), "{snapshot}");
        assert!(
            snapshot.contains("type a prompt and press enter"),
            "{snapshot}"
        );
        assert!(snapshot.contains("enter  send"), "{snapshot}");
        assert!(max_line_width(&snapshot) <= 80, "{snapshot}");
    }

    #[test]
    fn user_and_assistant_rows_are_distinct() {
        let mut app = app(80, 24);
        app.push_user("hello there");
        app.on_cli_event(CliEvent::Stream(StreamEvent::Text(
            "# Answer\n\nsome **bold** text\n".into(),
        )));
        app.on_cli_event(CliEvent::Stream(StreamEvent::Finish {
            summary: String::new(),
        }));
        let snapshot = render_to_string(&app, 80, 24);
        assert!(snapshot.contains("hello there"), "{snapshot}");
        assert!(snapshot.contains("Answer"), "{snapshot}");
        assert!(snapshot.contains("some bold text"), "{snapshot}");
    }

    #[test]
    fn tool_trace_is_one_compact_line() {
        let mut app = app(80, 24);
        app.push_tool("view_file", "src/main.rs", None);
        app.push_tool("view_file", "", Some(true));
        let snapshot = render_to_string(&app, 80, 24);
        assert!(snapshot.contains("view_file"), "{snapshot}");
        assert!(snapshot.contains("src/main.rs"), "{snapshot}");
        assert!(snapshot.contains('✓'), "{snapshot}");
    }

    #[test]
    fn plan_card_and_completion_menu_fit() {
        let mut app = app(80, 24);
        app.on_cli_event(CliEvent::Plan {
            plan_id: "p1".into(),
            goal: "ship the demo".into(),
            steps: vec!["first step".into(), "second step".into()],
        });
        app.editor.set_text("/he");
        app.completion = crate::tui::completion::completion_for("/he", 3);
        let snapshot = render_to_string(&app, 80, 24);
        assert!(snapshot.contains("plan · ship the demo"), "{snapshot}");
        assert!(snapshot.contains("┌─ plan"), "{snapshot}");
        assert!(snapshot.contains("complete"), "{snapshot}");
        assert!(snapshot.contains("/help"), "{snapshot}");
        assert!(max_line_width(&snapshot) <= 80, "{snapshot}");
    }

    #[test]
    fn help_overlay_lists_keys_and_commands() {
        let mut app = app(80, 24);
        app.help = true;
        let snapshot = render_to_string(&app, 80, 24);
        assert!(snapshot.contains("keys · commands"), "{snapshot}");
        assert!(snapshot.contains("shift+enter"), "{snapshot}");
        assert!(snapshot.contains("/status"), "{snapshot}");
    }

    #[test]
    fn search_overlay_shows_query_and_hits() {
        let mut app = app(80, 24);
        app.history.add("fix the build");
        app.history.add("run the tests");
        app.on_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('r'),
            crossterm::event::KeyModifiers::CONTROL,
        ));
        for c in "fix".chars() {
            app.on_key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(c),
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        let snapshot = render_to_string(&app, 80, 24);
        assert!(snapshot.contains("history search"), "{snapshot}");
        assert!(snapshot.contains("search  fix"), "{snapshot}");
        assert!(snapshot.contains("fix the build"), "{snapshot}");
    }

    #[test]
    fn narrow_terminal_does_not_overflow_or_panic() {
        for width in [20u16, 32, 60] {
            let mut app = app(width as usize, 16);
            app.push_user("a fairly long prompt that must wrap at every width");
            app.on_cli_event(CliEvent::Stream(StreamEvent::Text(
                "```rust\nfn main() { let x = 1; }\n```\n".into(),
            )));
            app.editor.set_text("typing something long");
            let snapshot = render_to_string(&app, width, 16);
            assert!(
                max_line_width(&snapshot) <= width as usize,
                "width {width}:\n{snapshot}"
            );
        }
    }

    #[test]
    fn resize_snapshot_rewraps() {
        let mut app = app(80, 24);
        app.push_user(&"alpha beta gamma delta ".repeat(6));
        let wide = render_to_string(&app, 80, 24);
        app.set_size(40, 24);
        let narrow = render_to_string(&app, 40, 24);
        assert!(wide.lines().count() >= 1);
        assert!(max_line_width(&narrow) <= 40, "{narrow}");
        assert!(
            narrow.lines().filter(|l| l.contains("alpha")).count()
                > wide.lines().filter(|l| l.contains("alpha")).count(),
            "narrow should wrap into more rows"
        );
    }

    #[test]
    fn running_state_shows_activity_and_elapsed() {
        let mut app = app(80, 24);
        app.start_run(Instant::now());
        let snapshot = render_to_string(&app, 80, 24);
        assert!(snapshot.contains("waiting"), "{snapshot}");
        assert!(snapshot.contains("0s"), "{snapshot}");
    }

    /// Frame cost after a long transcript: this is the "coalesced frames, no
    /// full redraw per token" budget, measured rather than asserted by feel.
    #[test]
    fn bench_draw_frames() {
        use std::time::Instant as StdInstant;
        let mut app = app(100, 40);
        for i in 0..300 {
            app.push_user(&format!(
                "prompt {i} with some words to wrap on a wide terminal"
            ));
        }
        let backend = ratatui::backend::TestBackend::new(100, 40);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        let frames = 200u32;
        let started = StdInstant::now();
        for _ in 0..frames {
            terminal
                .draw(|frame| render(frame, &app))
                .expect("draw frame");
        }
        let elapsed = started.elapsed();
        eprintln!(
            "BENCH draw: {frames} frames at 100x40 over {} lines in {:?} ({:.0} fps, {:.2} ms/frame)",
            app.transcript.lines(),
            elapsed,
            frames as f64 / elapsed.as_secs_f64(),
            elapsed.as_secs_f64() * 1000.0 / frames as f64
        );
        assert!(
            elapsed < std::time::Duration::from_secs(5),
            "draw too slow: {elapsed:?}"
        );
    }

    #[test]
    fn exact_empty_frame_snapshot() {
        let app = app(60, 13);
        let snapshot = render_to_string(&app, 60, 13);
        let rows: Vec<&str> = snapshot.lines().collect();
        assert_eq!(rows[0], "◆ haru  proj · deepseek-v4.1-flash · idle · 0s");
        assert_eq!(rows[1], "─".repeat(60));
        assert_eq!(rows[2], "◆ haru  terminal agent window");
        assert_eq!(rows[3], "");
        assert_eq!(rows[4], "project  proj   model  deepseek-v4.1-flash");
        assert_eq!(rows[5], "backend  desktop · http://127.0.0.1:4318");
        assert_eq!(rows[6], "account  ada@example.test · CLI");
        assert_eq!(rows[7], "");
        assert_eq!(
            rows[8],
            "type a prompt and press enter · / for commands · ? for help"
        );
        assert!(rows[9].starts_with("┌ prompt "), "{:?}", rows[9]);
        assert!(rows[9].ends_with('┐'), "{:?}", rows[9]);
        assert!(
            rows[10].starts_with('│') && rows[10].ends_with('│'),
            "{:?}",
            rows[10]
        );
        assert!(
            rows[11].starts_with('└') && rows[11].ends_with('┘'),
            "{:?}",
            rows[11]
        );
        assert_eq!(rows.len(), 13);
        assert!(
            rows[12].starts_with("enter  send · shift+enter  newline"),
            "{:?}",
            rows[12]
        );
        assert!(
            rows[12].ends_with('…'),
            "hint is clipped to the width: {:?}",
            rows[12]
        );
    }
}
