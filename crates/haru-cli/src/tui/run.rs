//! Terminal lifecycle and the interactive event loop.
//!
//! One task owns the terminal: it reads crossterm events and drives the backend
//! run as a future in the same `tokio::select!`, so a streamed token and a key
//! press are handled on the same runtime without a second thread or a channel
//! across runtimes (reqwest connections are bound to the runtime that made
//! them). The backend's event callback only pushes into a plain queue that the
//! loop drains between polls.

use std::io::{self, IsTerminal, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste, Event, EventStream};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use futures_util::StreamExt;
use haru_config::GlobalConfig;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;

use crate::chat::ChatOptions;
use crate::client::{Backend, CliEvent, StreamEvent};
use crate::ui::{self, Palette};

use super::app::{Action, App, AppSetup, RunPhase};
use super::demo as demo_script;
use super::editor::History;
use super::render::render;

/// May the interactive window run? Pure so the matrix is testable: both ends
/// must be a terminal, `TERM=dumb` means no cursor control, and `--plain`
/// (or `HARU_NO_TUI`) opts out.
pub fn supported(stdin_tty: bool, stdout_tty: bool, term_dumb: bool, no_tui: bool) -> bool {
    !no_tui && stdin_tty && stdout_tty && !term_dumb
}

pub fn supported_from_env(plain: bool) -> bool {
    let term = std::env::var("TERM").unwrap_or_default();
    let no_tui = plain || std::env::var_os("HARU_NO_TUI").is_some();
    supported(
        io::stdin().is_terminal(),
        io::stdout().is_terminal(),
        term == "dumb",
        no_tui,
    )
}

/// The full-window chat.
pub fn run(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    backend: Backend,
    options: ChatOptions,
) -> Result<(), String> {
    run_inner(rt, config, Some(backend), options, false)
}

/// `haru --demo`: the same window with a scripted stream and no daemon.
/// Without a terminal it replays the script as plain text instead.
pub fn demo(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    options: ChatOptions,
    plain: bool,
) -> Result<(), String> {
    if !supported_from_env(plain) {
        play_demo_plain(&options.dir);
        return Ok(());
    }
    run_inner(rt, config, None, options, true)
}

// ------------------------------------------------------------- terminal

struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    active: bool,
}

impl TerminalGuard {
    fn enter() -> Result<Self, String> {
        enable_raw_mode().map_err(|error| format!("terminal: {error}"))?;
        if let Err(error) = execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste) {
            let _ = disable_raw_mode();
            return Err(format!("terminal: {error}"));
        }
        install_panic_hook();
        match Terminal::new(CrosstermBackend::new(io::stdout())) {
            Ok(terminal) => Ok(Self {
                terminal,
                active: true,
            }),
            Err(error) => {
                let _ = disable_raw_mode();
                let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableBracketedPaste);
                Err(format!("terminal: {error}"))
            }
        }
    }

    fn restore(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let _ = disable_raw_mode();
        let _ = self.terminal.show_cursor();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableBracketedPaste);
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

/// A panic must not leave the terminal in raw mode with the alternate screen on.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableBracketedPaste);
        previous(info);
    }));
}

// ------------------------------------------------------------ the loop

fn run_inner(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    backend: Option<Backend>,
    mut options: ChatOptions,
    demo_mode: bool,
) -> Result<(), String> {
    let history_path = haru_config::dir().join("history.txt");
    let history = History::load(&history_path);
    let (width, height) = crossterm::terminal::size().unwrap_or((100, 30));
    let thread = options
        .thread
        .clone()
        .unwrap_or_else(|| format!("cli-{}", uuid::Uuid::new_v4().simple()));
    let model = crate::chat::model_label(config, &options);
    let backend_label = backend
        .as_ref()
        .map(Backend::label)
        .unwrap_or_else(|| "demo · no daemon".to_string());
    // Who is signed in — the CLI's own login first, then the desktop's account
    // (shared with the CLI), probed only when the window is not a demo.
    let account_label = if demo_mode {
        "demo · not signed in".to_string()
    } else if config.is_logged_in() {
        let who = if config.account.email.is_empty() {
            config.account.user_id.clone()
        } else {
            config.account.email.clone()
        };
        format!("{who} · CLI")
    } else {
        match crate::login::desktop_account() {
            Some(desktop) if desktop.signed_in => {
                let who = desktop
                    .email
                    .or(desktop.user_id)
                    .unwrap_or_else(|| "Aleph account".to_string());
                format!("{who} · Aleph desktop")
            }
            _ => "not signed in · haru login".to_string(),
        }
    };
    let mut app = App::new(
        AppSetup {
            project: options.dir.clone(),
            model,
            backend: backend_label,
            account: account_label,
            thread,
            palette: Palette::from_env(),
            width: width as usize,
            height: height as usize,
        },
        history,
    );
    // When no CLI provider is pinned the welcome card notes that runs use the
    // desktop's configured provider (render_transcript), so the card stays up
    // until the first prompt instead of being hidden by a startup note.
    if demo_mode {
        app.push_note("demo mode · scripted run · type a prompt to replay it · /help lists keys");
        // `haru --demo` plays the script immediately; typing a prompt replays it.
        app.start_demo(Instant::now());
    }

    let mut guard = TerminalGuard::enter()?;
    let result = rt.block_on(event_loop(
        &mut guard.terminal,
        &mut app,
        config,
        backend,
        &mut options,
        demo_mode,
    ));
    let _ = app.history.save(&history_path);
    result
}

fn draw(terminal: &mut Terminal<CrosstermBackend<Stdout>>, app: &App) -> Result<(), String> {
    terminal
        .draw(|frame| render(frame, app))
        .map(|_| ())
        .map_err(|error| format!("draw: {error}"))
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    app: &mut App,
    config: &mut GlobalConfig,
    mut backend: Option<Backend>,
    options: &mut ChatOptions,
    demo_mode: bool,
) -> Result<(), String> {
    let mut events = EventStream::new();
    let (tx, rx) = std::sync::mpsc::channel::<CliEvent>();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut pending: Option<String> = None;
    let mut redraw = true;
    let mut quit = false;

    // `--demo` starts with the scripted run already playing.
    if demo_mode && app.demo_active() {
        drive_demo(terminal, &mut events, app, &mut quit).await?;
        redraw = true;
    }

    while !quit {
        // Fold every buffered backend event before the next frame: N tokens
        // cost one redraw, not N.
        while let Ok(event) = rx.try_recv() {
            app.on_cli_event(event);
            redraw = true;
        }
        if redraw {
            draw(terminal, app)?;
            redraw = false;
        }

        if let Some(prompt) = pending.take() {
            if demo_mode {
                if app.pending_question.is_some() {
                    match app.answer_demo_question(&prompt) {
                        Ok(note) => app.push_note(&note),
                        Err(error) => app.push_error(&error),
                    }
                } else {
                    app.push_user(&prompt);
                    app.start_demo(Instant::now());
                    drive_demo(terminal, &mut events, app, &mut quit).await?;
                }
                redraw = true;
            } else if app.pending_question.is_some() {
                handle_command(
                    "answer",
                    &prompt,
                    app,
                    config,
                    options,
                    backend.as_mut(),
                    terminal,
                    &mut quit,
                    demo_mode,
                )
                .await?;
                redraw = true;
            } else if let Some(backend) = backend.as_mut() {
                app.push_user(&prompt);
                let started = Instant::now();
                app.start_run(started);
                let request = crate::chat::build_run_request(config, options, &app.thread, &prompt);
                let tx = tx.clone();
                let cancel_flag = cancel.clone();
                let mut on_event = move |event: CliEvent| {
                    let _ = tx.send(event);
                    !cancel_flag.load(Ordering::Relaxed)
                };
                let mut run = Box::pin(backend.run_rich(&request, &mut on_event));
                // Drive the run and the terminal together until it ends — or
                // until the user detaches with Ctrl+D. The backend owns the
                // session, so detaching closes only this window; the run keeps
                // going (on the desktop daemon or the background worker).
                let mut detached = false;
                let result: Option<Result<crate::client::RunResult, String>> = loop {
                    while let Ok(event) = rx.try_recv() {
                        app.on_cli_event(event);
                    }
                    draw(terminal, app)?;
                    tokio::select! {
                        biased;
                        result = &mut run => break Some(result),
                        event = events.next() => {
                            match event {
                                Some(Ok(Event::Key(key))) => {
                                    handle_run_key(app, key, &cancel, &mut quit);
                                    if quit {
                                        detached = true;
                                        break None;
                                    }
                                }
                                Some(Ok(Event::Paste(text))) => { app.on_paste(&text); }
                                Some(Ok(Event::Resize(w, h))) => app.set_size(w as usize, h as usize),
                                Some(Ok(_)) => {}
                                Some(Err(_)) | None => {
                                    quit = true;
                                    break None;
                                }
                            }
                        }
                        _ = tokio::time::sleep(super::app::TICK) => app.tick(Instant::now()),
                    }
                };
                drop(run);
                match result {
                    Some(Ok(run_result)) => app.finish_run_result(&run_result, started.elapsed()),
                    Some(Err(error)) => {
                        app.finish_run("failed", Some(error), None, started.elapsed())
                    }
                    None => {
                        // Detached (or the terminal went away): the run is still
                        // executing on the backend. Quit without cancelling it.
                        app.push_note(if detached {
                            "detached · the run keeps going in the background · haru runs · haru resume <thread>"
                        } else {
                            "left the run running in the background"
                        });
                        quit = true;
                    }
                }
                // The daemon keeps a question waiting outside the event stream;
                // one bounded lookup after the run puts its card in front of the
                // user without ever hanging the window.
                if let Some(session_id) = app.session_id.clone() {
                    if app.phase != RunPhase::Failed {
                        draw(terminal, app)?;
                        if let Ok(Ok(Some(question))) = tokio::time::timeout(
                            Duration::from_secs(3),
                            backend.pending_question(&session_id),
                        )
                        .await
                        {
                            app.push_question(&question);
                        }
                    }
                }
                redraw = true;
            } else {
                app.push_error("no backend connected");
            }
            if let Some(next) = app.pop_queued() {
                pending = Some(next);
                continue;
            }
        }

        if quit {
            break;
        }
        let tick = if app.needs_animation() {
            super::app::TICK
        } else {
            Duration::from_millis(500)
        };
        tokio::select! {
            event = events.next() => match event {
                Some(Ok(Event::Key(key))) => {
                    let action = app.on_key(key);
                    match action {
                        Action::Quit => quit = true,
                        Action::Submit(text) => pending = Some(text),
                        Action::Slash { name, args } => {
                            if name == "login" {
                                if demo_mode {
                                    app.push_note("sign-in is not available in demo mode");
                                } else {
                                    spawn_tui_login(tx.clone(), args.clone(), app);
                                }
                            } else {
                                handle_command(
                                    &name,
                                    &args,
                                    app,
                                    config,
                                    options,
                                    backend.as_mut(),
                                    terminal,
                                    &mut quit,
                                    demo_mode,
                                )
                                .await?;
                            }
                        }
                        Action::Cancel | Action::None | Action::Redraw => {}
                    }
                    redraw = true;
                }
                Some(Ok(Event::Paste(text))) => {
                    app.on_paste(&text);
                    redraw = true;
                }
                Some(Ok(Event::Resize(width, height))) => {
                    app.set_size(width as usize, height as usize);
                    redraw = true;
                }
                Some(Ok(_)) => {}
                Some(Err(_)) | None => quit = true,
            },
            _ = tokio::time::sleep(tick) => {
                app.tick(Instant::now());
                redraw = true;
            }
        }
    }
    Ok(())
}

/// Keys while a run is in flight: Ctrl+C asks the callback to stop, Enter
/// queues the next prompt, local commands still work.
fn handle_run_key(
    app: &mut App,
    key: crossterm::event::KeyEvent,
    cancel: &AtomicBool,
    quit: &mut bool,
) {
    match app.on_key(key) {
        Action::Cancel => cancel.store(true, Ordering::Relaxed),
        Action::Quit => *quit = true,
        Action::Submit(text) => {
            app.queued.push(text.clone());
            let first = text.lines().next().unwrap_or("").to_string();
            app.push_note(&format!("queued · {first}"));
        }
        Action::Slash { name, args } => {
            // Only local commands while the backend is borrowed by the run.
            match name.as_str() {
                "help" => app.help = true,
                "status" => app.push_note(&format!(
                    "project {} · thread {} · backend {} · model {}",
                    app.project, app.thread, app.backend, app.model
                )),
                "clear" => app.clear_transcript(),
                "search" => app.open_search(),
                "new" => {
                    app.thread = format!("cli-{}", uuid::Uuid::new_v4().simple());
                    app.push_note(&format!("new thread {}", app.thread));
                }
                "exit" | "quit" => app.push_note("stop the run first (ctrl+c)"),
                other => app.push_error(&format!(
                    "/{other} is unavailable while a run is active · /help"
                )),
            }
            let _ = args;
        }
        Action::None | Action::Redraw => {}
    }
}

/// `/login` inside the window: start the web sign-in link on a background
/// thread, open the browser, and report through the normal notice channel so
/// the window stays interactive while waiting for approval.
fn spawn_tui_login(tx: std::sync::mpsc::Sender<CliEvent>, args: String, app: &mut App) {
    let dashboard = {
        let trimmed = args.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    app.push_note("signing in to Aleph…");
    std::thread::spawn(move || {
        let notify = |text: String| {
            let _ = tx.send(CliEvent::Stream(StreamEvent::Notice(text)));
        };
        let mut config = match GlobalConfig::load_or_init() {
            Ok(config) => config,
            Err(error) => {
                notify(format!("sign-in failed: {error}"));
                return;
            }
        };
        let pending = match crate::login::begin_login(&mut config, dashboard.as_deref()) {
            Ok(pending) => pending,
            Err(error) => {
                notify(format!("sign-in failed: {error}"));
                return;
            }
        };
        crate::login::open_in_browser(&pending.link_url);
        notify(format!(
            "open this link to sign in: {} · code {}",
            pending.link_url, pending.code
        ));
        match crate::login::wait_for_login(&mut config, &pending, None) {
            Ok(account) => {
                let who = if account.email.is_empty() {
                    account.user_id.clone()
                } else {
                    account.email.clone()
                };
                notify(format!("signed in as {who} · saved to ~/.haru/cli.toml"));
            }
            Err(error) => notify(format!("sign-in failed: {error}")),
        }
    });
}

/// The demo run: tick-driven script, keys handled the same way.
async fn drive_demo(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    events: &mut EventStream,
    app: &mut App,
    quit: &mut bool,
) -> Result<(), String> {
    while app.demo_active() && !*quit {
        draw(terminal, app)?;
        tokio::select! {
            event = events.next() => match event {
                Some(Ok(Event::Key(key))) => match app.on_key(key) {
                    Action::Cancel => app.cancel_demo(),
                    Action::Quit => *quit = true,
                    Action::Submit(text) => {
                        app.queued.push(text.clone());
                        app.push_note(&format!("queued · {}", text.lines().next().unwrap_or("")));
                    }
                    Action::Slash { name, args } => {
                        if name == "exit" || name == "quit" {
                            app.push_note("stop the demo first (ctrl+c)");
                        } else {
                            app.handle_local_command(&name, &args);
                        }
                    }
                    Action::None | Action::Redraw => {}
                },
                Some(Ok(Event::Paste(text))) => { app.on_paste(&text); }
                Some(Ok(Event::Resize(w, h))) => app.set_size(w as usize, h as usize),
                Some(Ok(_)) => {}
                Some(Err(_)) | None => *quit = true,
            },
            _ = tokio::time::sleep(super::app::TICK) => app.tick(Instant::now()),
        }
    }
    Ok(())
}

// --------------------------------------------------------- slash commands

#[allow(clippy::too_many_arguments)]
async fn handle_command(
    name: &str,
    args: &str,
    app: &mut App,
    config: &mut GlobalConfig,
    options: &mut ChatOptions,
    backend: Option<&mut Backend>,
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    quit: &mut bool,
    demo_mode: bool,
) -> Result<(), String> {
    match name {
        "help" => app.help = true,
        "new" => {
            app.thread = format!("cli-{}", uuid::Uuid::new_v4().simple());
            app.push_note(&format!("new thread {}", app.thread));
        }
        "dir" => {
            if args.is_empty() {
                app.push_note(&format!("project {}", app.project));
            } else if std::path::Path::new(args).is_dir() {
                let absolute = std::path::absolute(args)
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|_| args.to_string());
                app.project = absolute.clone();
                options.dir = absolute;
                app.push_note(&format!("project {}", app.project));
            } else {
                app.push_error(&format!("not a directory: {args}"));
            }
        }
        "model" => {
            if args.is_empty() {
                app.push_note(&format!("model {}", app.model));
            } else {
                app.model = args.to_string();
                options.model = Some(args.to_string());
                config.provider.model = args.to_string();
                match config.save() {
                    Ok(()) => app.push_note(&format!("model {args} · saved to cli.toml")),
                    Err(error) => app.push_error(&format!("model {args} · not saved: {error}")),
                }
            }
        }
        "status" => app.push_note(&format!(
            "project {} · thread {} · backend {} · model {}",
            app.project, app.thread, app.backend, app.model
        )),
        "search" => app.open_search(),
        "clear" => app.clear_transcript(),
        "exit" | "quit" => *quit = true,
        "answer" => {
            // Demo mode has no daemon: the pending demo question is answered
            // locally, exactly like typing the answer at the prompt.
            if demo_mode {
                if app.pending_question.is_none() {
                    app.push_note("no question is waiting");
                    return Ok(());
                }
                if args.is_empty() {
                    app.push_note("type the answer, or /answer <text> · esc dismisses");
                    return Ok(());
                }
                match app.answer_demo_question(args) {
                    Ok(note) => app.push_note(&note),
                    Err(error) => app.push_error(&error),
                }
                return Ok(());
            }
            let Some(backend) = backend else {
                app.push_error("no backend connected");
                return Ok(());
            };
            let pending = app.pending_question.clone();
            match pending {
                Some(question) => {
                    if args.is_empty() {
                        app.push_note("type the answer, or /answer <text> · esc dismisses");
                        return Ok(());
                    }
                    let answer = match crate::compose_question_answer(&question, args) {
                        Ok(answer) => answer,
                        Err(error) => {
                            app.push_error(&error);
                            return Ok(());
                        }
                    };
                    let request =
                        answer_request(config, options, answer, Some(question.question_id.clone()));
                    app.push_note("sending answer…");
                    draw(terminal, app)?;
                    match tokio::time::timeout(
                        Duration::from_secs(20),
                        backend.answer_question(&question.session_id, &request),
                    )
                    .await
                    {
                        Ok(Ok(value)) => {
                            let follow_up = value
                                .get("follow_up_session_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("started");
                            app.push_note(&format!("answer sent · follow-up {follow_up}"));
                            app.clear_question();
                        }
                        Ok(Err(error)) => app.push_error(&error.message),
                        Err(_) => app.push_error("answer timed out"),
                    }
                }
                None => {
                    let Some(session_id) = app.session_id.clone() else {
                        app.push_note("no session has run yet");
                        return Ok(());
                    };
                    app.push_note("checking for a pending question…");
                    draw(terminal, app)?;
                    match tokio::time::timeout(
                        Duration::from_secs(3),
                        backend.pending_question(&session_id),
                    )
                    .await
                    {
                        Ok(Ok(Some(question))) => app.push_question(&question),
                        Ok(Ok(None)) => app.push_note("no question is waiting"),
                        Ok(Err(error)) => app.push_error(&error.message),
                        Err(_) => app.push_error("question lookup timed out"),
                    }
                }
            }
        }
        other => app.push_error(&format!("unknown command /{other} · /help")),
    }
    Ok(())
}

fn answer_request(
    config: &GlobalConfig,
    options: &ChatOptions,
    answer: String,
    question_id: Option<String>,
) -> crate::client::AnswerRequest {
    let connected = config.is_connected();
    crate::client::AnswerRequest {
        answer,
        question_id,
        provider: options
            .provider
            .clone()
            .or_else(|| connected.then(|| config.provider.id.clone())),
        model: options
            .model
            .clone()
            .or_else(|| connected.then(|| config.provider.model.clone())),
        endpoint_url: connected.then(|| config.provider.endpoint.clone()),
        api_key: config.resolved_api_key(),
    }
}

// --------------------------------------------------------- plain demo

/// No terminal: replay the script through the same plain renderers as a
/// one-shot run, so `haru --demo | tee` is readable and parseable.
fn play_demo_plain(dir: &str) {
    let palette = crate::ui::palette();
    let width = crate::ui::width();
    ui::header("demo", dir, "demo · no daemon", "demo-thread");
    let mut markdown = ui::MarkdownStream::new(palette, width);
    for (_, event) in demo_script::events() {
        match event {
            CliEvent::Stream(StreamEvent::Text(text)) => {
                for line in markdown.push_chunk(&text) {
                    println!("{line}");
                }
            }
            CliEvent::Stream(StreamEvent::ToolStart { name, hint }) => {
                for line in markdown.finish() {
                    println!("{line}");
                }
                println!("{}", ui::tool_line(&name, &hint, None, palette));
            }
            CliEvent::Stream(StreamEvent::ToolEnd { name, ok, error }) => {
                println!("{}", ui::tool_line(&name, "", Some(ok), palette));
                if let Some(error) = error {
                    println!("    {}", palette.dim(error));
                }
            }
            CliEvent::Stream(StreamEvent::Verification { ok, detail }) => {
                println!("{}", ui::verify_line(ok, &detail, palette));
            }
            CliEvent::Stream(StreamEvent::Retry { attempt, delay_ms }) => {
                println!(
                    "{}",
                    ui::note_line(
                        &format!(
                            "stream dropped · retrying in {:.1}s (attempt {attempt})",
                            delay_ms as f64 / 1000.0
                        ),
                        palette
                    )
                );
            }
            CliEvent::Stream(StreamEvent::Step { .. }) => {}
            CliEvent::Stream(StreamEvent::Ledger(progress)) => {
                println!("{}", ui::note_line(&progress.line(), palette));
            }
            CliEvent::Stream(StreamEvent::Notice(message)) => {
                println!("{}", ui::note_line(&message, palette));
            }
            CliEvent::Stream(StreamEvent::Finish { summary }) => {
                for line in markdown.finish() {
                    println!("{line}");
                }
                if !summary.is_empty() {
                    println!("{}", ui::note_line(&summary, palette));
                }
            }
            CliEvent::Stream(StreamEvent::Error(message)) => {
                println!("{}", ui::error_line(&message, palette));
            }
            CliEvent::Plan { goal, steps, .. } => {
                println!("{}", palette.bold(format!("plan · {goal}")));
                for line in ui::plan_card(&steps, width, palette) {
                    println!("{line}");
                }
            }
            CliEvent::ToolApproval { sentence, .. } => {
                for line in ui::approval_card("tool approval", &sentence, width, palette) {
                    println!("{line}");
                }
            }
            CliEvent::ToolApprovalResolved { approved } => println!(
                "{}",
                ui::note_line(
                    &format!(
                        "tool approval {}",
                        if approved { "granted" } else { "denied" }
                    ),
                    palette
                )
            ),
            CliEvent::Finish(summary) => {
                for line in markdown.finish() {
                    println!("{line}");
                }
                if !summary.is_empty() {
                    println!("{}", ui::note_line(&summary, palette));
                }
            }
            CliEvent::Failed(message) => println!("{}", ui::error_line(&message, palette)),
            CliEvent::Ignore => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tty_matrix_gates_the_interactive_window() {
        // Interactive only with both ends a terminal.
        assert!(supported(true, true, false, false));
        // A pipe on either end keeps plain output.
        assert!(!supported(false, true, false, false));
        assert!(!supported(true, false, false, false));
        // Dumb terminals and explicit opt-outs.
        assert!(!supported(true, true, true, false));
        assert!(!supported(true, true, false, true));
        // Even with a TTY, --plain wins.
        assert!(!supported(true, true, false, true));
    }

    #[test]
    fn answer_request_carries_config_defaults() {
        let config = GlobalConfig::default();
        let options = ChatOptions {
            dir: ".".into(),
            prompt: None,
            thread: None,
            kind: None,
            apply: false,
            model: None,
            provider: None,
        };
        let request = answer_request(&config, &options, "yes".into(), Some("q1".into()));
        assert_eq!(request.answer, "yes");
        assert_eq!(request.question_id.as_deref(), Some("q1"));
        assert!(request.provider.is_none());
        assert!(request.model.is_none());
    }
}
