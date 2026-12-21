//! `haru` - agentic coding in the terminal.
//!
//! The CLI is a front-end to the same harness the desktop runs. It discovers the
//! desktop through `~/.haru/daemon.json`; a headless `haru-server` (Fly.io, a
//! sprite, any host) is the `[remote]` backend. `haru connect` writes the shared
//! `~/.haru/cli.toml` that the desktop imports.
//!
//! The binary is `haru-cli` because the desktop already owns `haru.exe` in the
//! Cargo target directory. The release and the repo shim expose it as `haru`.

mod background;
mod chat;
mod client;
mod connect;
mod doctor;
mod login;
mod telemetry_cmd;
mod tui;
mod ui;
mod update;

use haru_config::GlobalConfig;

const HELP: &str = "\
haru - agentic coding in the terminal

USAGE
  haru                          interactive agent window (a prompt piped on stdin is one run)
  haru \"prompt\"                 one-shot run
  haru run \"prompt\"             one-shot run (alias; --json for JSON-lines output)
  haru chat [prompt]            explicit chat
  haru resume <thread> [prompt] continue a thread (same history as the desktop rail)
  haru pr \"goal\" [--apply]      PR agent (standalone runner if desktop closed, or daemon)
  haru pr --standalone \"goal\"   short-lived ephemeral PR task (no daemon)
  haru task --kind bug \"goal\"   headless task (remote harness or --standalone)

  haru threads [--json]         list threads on the desktop daemon
  haru thread <id> [--json]     open one thread (runs, files changed)
  haru status [--json]         daemon or server status (version, runs, queue)
  haru runs [--json]           list sessions/runs on the daemon
  haru tasks [--json]          list headless-server tasks
  haru task-artifact <id>      print a task's Markdown report
  haru task-diff <id>          print a task's unified diff
  haru queue [--dir <path>] [--cancel <id>] [--json]
                                list the project run queue, or cancel one entry
  haru steer <session> <msg>    steer a running session (queued until its next turn)
  haru approve <session> [id]   approve a pending tool approval (or the plan gate)
  haru deny <session> [id]      deny a pending tool approval (or reject the plan)
  haru answer <session> [text]  show a pending question, or answer it with text or
                                option numbers (e.g. 1 or 2,3)
  haru reject-plan <session>    reject a plan waiting for approval
  haru skills [--json]          list skills available to the project
  haru cancel <session>         abort a running session (exit 130 semantics)
  haru memory [query] [--limit N] [--json]
                                search shared (approved) memory on the daemon

  haru connect                  connect a model
  haru login [--no-browser]     sign in to your Aleph account (opens a web link)
  haru whoami [--json]          show the signed-in account (CLI or desktop)
  haru logout                   sign out of the CLI account
  haru background <command>     start | stop | status | logs — detached task runner
                                that keeps runs going after the CLI or desktop exits
  haru doctor [--json]          diagnose config, backend and telemetry
  haru --demo                   try the interactive window offline (scripted run)
  haru update [--check] [--json] self-update from the configured feed
  haru telemetry <command>      local behaviour telemetry
  haru help | version

OPTIONS
  --dir <path>        project (default: config, then current directory)
  --plain             line editor instead of the full-window TUI
  --demo              scripted interactive demo: no daemon, no provider key
  --worktree <path>   run in this worktree checkout instead of --dir
  --model <id>        override the configured model
  --provider <id>     override the configured provider
  --thread <id>       continue a specific thread
  --server <url>      use a headless haru-server instead of the desktop
  --token <token>     token for --server / remote telemetry
  --remote            force the remote backend
  --local             force the desktop backend
  --standalone        run one short-lived task via haru-server run without any daemon
  --once              alias for --standalone single-task execution
  --kind <kind>       remote/standalone task kind: edit | bug | pr
  --apply             task may write (default: read-only)
  --limit <n>         memory search result limit (default 10)
  --cancel <id>       queue entry to cancel (with `haru queue`)
  --json              machine-readable output (JSON lines for runs, one JSON
                      object for list/status commands)
  --verify <cmd>      verification command for --standalone runs
  --repo-url <url>    remote git repository URL to clone for --standalone
  --ref <ref>         branch/commit to checkout for --standalone
  --artifact-out <p>  write standalone Markdown report to <path>
  --diff-out <p>      write standalone unified diff to <path>

EXIT CODES for one-shot runs: 0 completed · 130 cancelled (Ctrl+C) · 1 failed

TELEMETRY
  haru telemetry status
  haru telemetry summary --days 7
  haru telemetry remote enable --url https://... [--token ...]
  haru telemetry remote disable
  haru telemetry sync [--dry-run]

The CLI and desktop share ~/.haru/cli.toml. `haru connect` is imported into
the desktop's encrypted provider store on its next launch.
";

struct Flags {
    dir: Option<String>,
    worktree: Option<String>,
    limit: Option<usize>,
    cancel_queue: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    server: Option<String>,
    token: Option<String>,
    thread: Option<String>,
    kind: Option<String>,
    key: Option<String>,
    endpoint: Option<String>,
    url: Option<String>,
    verify: Option<String>,
    repo_url: Option<String>,
    git_ref: Option<String>,
    artifact_out: Option<String>,
    diff_out: Option<String>,
    days: Option<u32>,
    apply: bool,
    local: bool,
    remote: bool,
    standalone: bool,
    json: bool,
    no_test: bool,
    check: bool,
    dry_run: bool,
    demo: bool,
    plain: bool,
    no_browser: bool,
}

impl Default for Flags {
    fn default() -> Self {
        Self {
            dir: None,
            worktree: None,
            limit: None,
            cancel_queue: None,
            model: None,
            provider: None,
            server: None,
            token: None,
            thread: None,
            kind: None,
            key: None,
            endpoint: None,
            url: None,
            verify: None,
            repo_url: None,
            git_ref: None,
            artifact_out: None,
            diff_out: None,
            days: None,
            apply: false,
            local: false,
            remote: false,
            standalone: false,
            json: false,
            no_test: false,
            check: false,
            dry_run: false,
            demo: false,
            plain: false,
            no_browser: false,
        }
    }
}

fn main() {
    // A staged update is swapped in before anything else, then the new binary
    // takes over with the same arguments.
    if update::apply_pending() {
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("haru: runtime: {error}");
            std::process::exit(1);
        }
    };
    let code = run(&runtime, &args);
    std::process::exit(code);
}

fn run(rt: &tokio::runtime::Runtime, args: &[String]) -> i32 {
    if args.first().map(String::as_str) == Some("help")
        || args.iter().any(|arg| arg == "--help" || arg == "-h")
    {
        println!("{HELP}");
        return 0;
    }
    if args.first().map(String::as_str) == Some("version")
        || args.iter().any(|arg| arg == "--version" || arg == "-V")
    {
        println!("haru-cli {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let mut flags = Flags::default();
    let mut positional: Vec<String> = Vec::new();
    if let Err(error) = parse_args(args, &mut flags, &mut positional) {
        return fail(&flags, &error);
    }
    if positional.first().map(String::as_str) == Some("connect") {
        positional.remove(0);
        return connect_command(&flags);
    }
    if positional.first().map(String::as_str) == Some("login") {
        positional.remove(0);
        let mut config = match GlobalConfig::load_or_init() {
            Ok(config) => config,
            Err(error) => return fail(&flags, &error),
        };
        let args = login::LoginArgs {
            dashboard_url: flags.url.clone(),
            no_browser: flags.no_browser,
            json: flags.json,
            timeout_secs: None,
        };
        return match login::run(&mut config, &args) {
            Ok(()) => 0,
            Err(error) => fail(&flags, &error),
        };
    }
    if positional.first().map(String::as_str) == Some("logout") {
        positional.remove(0);
        let mut config = match GlobalConfig::load_or_init() {
            Ok(config) => config,
            Err(error) => return fail(&flags, &error),
        };
        return match login::logout(&mut config, flags.json) {
            Ok(()) => 0,
            Err(error) => fail(&flags, &error),
        };
    }
    if positional.first().map(String::as_str) == Some("whoami") {
        positional.remove(0);
        let config = match GlobalConfig::load() {
            Ok(config) => config,
            Err(error) => return fail(&flags, &error),
        };
        return login::whoami(&config, flags.json);
    }
    if positional.first().map(String::as_str) == Some("background") {
        positional.remove(0);
        let config = match GlobalConfig::load_or_init() {
            Ok(config) => config,
            Err(error) => return fail(&flags, &error),
        };
        let _ = rt;
        return background::command(&config, &positional, flags.json);
    }
    if positional.first().map(String::as_str) == Some("doctor") {
        positional.remove(0);
        let config = match GlobalConfig::load() {
            Ok(config) => config,
            Err(error) => return fail(&flags, &error),
        };
        return doctor::run(rt, &config, flags.json);
    }
    if positional.first().map(String::as_str) == Some("update") {
        positional.remove(0);
        let config = match GlobalConfig::load() {
            Ok(config) => config,
            Err(error) => return fail(&flags, &error),
        };
        if flags.json {
            return update::run_json(&config, flags.check);
        }
        return match update::run(&config, flags.check) {
            Ok(()) => 0,
            Err(error) => {
                ui::error(&error);
                1
            }
        };
    }
    if positional.first().map(String::as_str) == Some("telemetry") {
        positional.remove(0);
        return telemetry_command(rt, &mut load_config_or_exit(), &flags, &positional);
    }

    let mut config = match GlobalConfig::load_or_init() {
        Ok(config) => config,
        Err(error) => return fail(&flags, &error),
    };
    update::auto_notice(&config);

    let dir = match resolve_dir(&flags, &config) {
        Ok(dir) => dir,
        Err(error) => return fail(&flags, &error),
    };

    // The demo window needs no daemon, provider or backend at all.
    if flags.demo {
        if flags.json {
            return fail(
                &flags,
                "--demo is interactive; drop --json (piped output stays plain)",
            );
        }
        return match chat::demo(rt, &mut config, dir, flags.plain) {
            Ok(()) => 0,
            Err(error) => {
                ui::error(&error);
                1
            }
        };
    }

    let mut program = positional;
    let mut kind = flags.kind.clone();
    if program.first().map(String::as_str) == Some("resume") {
        program.remove(0);
        if flags.thread.is_none() {
            match program.first().cloned() {
                Some(thread_id) => {
                    flags.thread = Some(thread_id);
                    program.remove(0);
                }
                None => return fail(&flags, "usage: haru resume <thread-id> [prompt]"),
            }
        }
    } else if program.first().map(String::as_str) == Some("pr") {
        program.remove(0);
        kind = Some("pr".to_string());
    } else if program.first().map(String::as_str) == Some("task") {
        program.remove(0);
        if kind.is_none() {
            kind = Some("bug".to_string());
        }
    } else if matches!(program.first().map(String::as_str), Some("chat" | "run")) {
        program.remove(0);
    }

    if matches!(
        program.first().map(String::as_str),
        Some(
            "threads"
                | "thread"
                | "status"
                | "runs"
                | "tasks"
                | "task-artifact"
                | "task-diff"
                | "queue"
                | "steer"
                | "approve"
                | "deny"
                | "answer"
                | "reject-plan"
                | "skills"
                | "cancel"
                | "abort"
                | "memory"
        )
    ) {
        return simple_command(rt, &config, &flags, &program);
    }

    let mut prompt = if program.is_empty() {
        None
    } else {
        Some(program.join(" "))
    };

    // Non-interactive stdin: a piped prompt is the one-shot prompt. With no
    // pipe and no terminal there is nobody to chat with, so fail loudly
    // instead of opening a REPL that immediately hits EOF.
    if prompt.is_none() && kind.is_none() {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            match stdin_prompt() {
                Some(text) => prompt = Some(text),
                None => {
                    return fail(
                        &flags,
                        "no prompt: pass a prompt argument or pipe one on stdin (e.g. `echo hi | haru`)",
                    )
                }
            }
        } else if flags.json {
            return fail(
                &flags,
                "haru --json needs a prompt: haru run --json \"prompt\"",
            );
        }
    }

    let env_standalone = matches!(
        std::env::var("HARU_STANDALONE").as_deref(),
        Ok("1" | "true" | "TRUE")
    );
    let can_run_without_daemon = (flags.standalone
        || env_standalone
        || (kind.is_some()
            && prompt.is_some()
            && !flags.local
            && !flags.remote
            && flags.server.is_none()))
        && !rt.block_on(client::desktop_reachable());

    if flags.standalone || env_standalone || can_run_without_daemon {
        let goal = prompt.unwrap_or_else(|| {
            if kind.as_deref() == Some("pr") {
                "Review the repository diff for bugs, regressions, and missing tests.".to_string()
            } else {
                "Inspect the repository and summarize status.".to_string()
            }
        });
        let run_args = client::StandaloneRunArgs {
            kind: kind.unwrap_or_else(|| "pr".to_string()),
            goal,
            dir,
            apply: flags.apply,
            model: flags.model,
            provider: flags.provider,
            verify: flags.verify,
            repo_url: flags.repo_url,
            git_ref: flags.git_ref,
            artifact_out: flags.artifact_out,
            diff_out: flags.diff_out,
            json: flags.json,
        };
        return match client::run_standalone_once(&config, &run_args) {
            Ok(code) => code,
            Err(error) => {
                ui::error(&error);
                1
            }
        };
    }

    let backend = match connect_backend(rt, &config, &flags) {
        Ok(backend) => backend,
        Err(error) => return fail(&flags, &error),
    };
    // The daemon keys worktrees by exact path, so a relative --worktree must
    // resolve to the same absolute checkout as --dir does.
    let worktree = match flags.worktree.as_deref() {
        Some(path) => match validate_dir(path) {
            Ok(path) => Some(path),
            Err(error) => return fail(&flags, &error),
        },
        None => None,
    };
    backend.set_worktree(worktree);

    if flags.json {
        let Some(prompt_text) = prompt.clone() else {
            return fail(
                &flags,
                "haru --json needs a prompt: haru run --json \"prompt\"",
            );
        };
        let request = build_request(&flags, &config, dir.clone(), prompt_text, kind.clone());
        return rt.block_on(client::run_once_json(
            &backend,
            &request,
            &mut std::io::stdout(),
        ));
    }

    // A prompt without --json is the human one-shot path: render it directly
    // (typed plan/approval cards, real exit codes) instead of entering the
    // interactive editor just to run once.
    if let Some(prompt_text) = prompt.clone() {
        let request = build_request(&flags, &config, dir.clone(), prompt_text, kind.clone());
        let code = rt.block_on(client::run_once_human(&backend, &request));
        crate::telemetry_cmd::maybe_sync(rt, &mut config);
        return code;
    }

    let chat_options = chat::ChatOptions {
        dir,
        prompt,
        thread: flags.thread.clone(),
        kind,
        apply: flags.apply,
        model: flags.model.clone(),
        provider: flags.provider.clone(),
    };
    match chat::interactive(rt, &mut config, backend, chat_options, flags.plain) {
        Ok(()) => 0,
        Err(error) => {
            ui::error(&error);
            1
        }
    }
}

/// The run request shared by the one-shot human and JSON paths: explicit flags
/// win, then the connected provider, then the desktop's own configuration.
fn build_request(
    flags: &Flags,
    config: &GlobalConfig,
    dir: String,
    prompt: String,
    kind: Option<String>,
) -> client::RunRequest {
    let connected = config.is_connected();
    client::RunRequest {
        dir,
        prompt,
        thread_id: Some(
            flags
                .thread
                .clone()
                .unwrap_or_else(|| format!("cli-{}", uuid::Uuid::new_v4().simple())),
        ),
        provider: flags
            .provider
            .clone()
            .or_else(|| connected.then(|| config.provider.id.clone())),
        model: flags
            .model
            .clone()
            .or_else(|| connected.then(|| config.provider.model.clone())),
        endpoint: connected.then(|| config.provider.endpoint.clone()),
        api_key: config.resolved_api_key(),
        mode: Some("build".to_string()),
        kind,
        apply: flags.apply,
    }
}

/// Print an error respecting `--json` (one parseable object on stdout) and
/// always scrubbing flag-provided secrets; returns exit code 1.
fn fail(flags: &Flags, message: &str) -> i32 {
    let secrets: Vec<&str> = [flags.token.as_deref(), flags.key.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let message = client::redact(message, &secrets);
    if flags.json {
        println!("{}", serde_json::json!({ "error": message }));
    } else {
        ui::error(&message);
    }
    1
}

/// Read a piped stdin prompt to EOF; `None` when it is empty/whitespace.
fn stdin_prompt() -> Option<String> {
    use std::io::Read as _;
    let mut buffer = String::new();
    std::io::stdin().read_to_string(&mut buffer).ok()?;
    let trimmed = buffer.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn connect_backend(
    rt: &tokio::runtime::Runtime,
    config: &GlobalConfig,
    flags: &Flags,
) -> Result<client::Backend, String> {
    let options = client::ConnectOptions {
        force_remote: flags.remote,
        force_local: flags.local,
        server: flags.server.clone().or_else(|| flags.url.clone()),
        token: flags.token.clone(),
    };
    rt.block_on(client::connect(config, &options))
}

fn value_text(value: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(|v| v.as_str()) {
            if !text.is_empty() {
                return text.to_string();
            }
        }
    }
    String::new()
}

fn emit_value(
    flags: &Flags,
    result: Result<serde_json::Value, client::ApiError>,
    human: impl FnOnce(&serde_json::Value),
) -> i32 {
    match result {
        Ok(value) => {
            if flags.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "null".to_string())
                );
            } else {
                human(&value);
            }
            0
        }
        Err(error) => fail(flags, &error.message),
    }
}

/// Non-interactive daemon commands: threads/runs/queue/steer/approve/cancel/
/// memory. Each maps onto exactly one daemon endpoint (or answers
/// "unsupported on this backend" for the headless server) — no invented routes.
fn simple_command(
    rt: &tokio::runtime::Runtime,
    config: &GlobalConfig,
    flags: &Flags,
    program: &[String],
) -> i32 {
    let command = program.first().map(String::as_str).unwrap_or("");
    let backend = match connect_backend(rt, config, flags) {
        Ok(backend) => backend,
        Err(error) => return fail(flags, &error),
    };
    let arg = |index: usize| program.get(index).cloned();
    match command {
        "threads" => emit_value(flags, rt.block_on(backend.threads()), |value| {
            print_threads(value);
        }),
        "thread" => {
            let Some(id) = arg(1) else {
                return fail(flags, "usage: haru thread <thread-id>");
            };
            emit_value(flags, rt.block_on(backend.thread(&id)), |value| {
                print_thread(value);
            })
        }
        "status" => emit_value(flags, rt.block_on(backend.status()), |value| {
            println!("  {} {}", ui::dim("backend"), backend.label());
            print_status(value);
        }),
        "runs" => emit_value(flags, rt.block_on(backend.runs()), |value| {
            print_runs(value);
        }),
        "tasks" => emit_value(flags, rt.block_on(backend.tasks()), |value| {
            print_tasks(value);
        }),
        "task-artifact" => {
            let Some(id) = arg(1) else {
                return fail(
                    flags,
                    "usage: haru task-artifact <task-id> [--artifact-out <path>]",
                );
            };
            emit_text(
                flags,
                rt.block_on(backend.task_artifact(&id)),
                flags.artifact_out.as_deref(),
                "artifact",
            )
        }
        "task-diff" => {
            let Some(id) = arg(1) else {
                return fail(flags, "usage: haru task-diff <task-id> [--diff-out <path>]");
            };
            emit_text(
                flags,
                rt.block_on(backend.task_diff(&id)),
                flags.diff_out.as_deref(),
                "diff",
            )
        }
        "queue" => {
            if let Some(queue_id) = &flags.cancel_queue {
                return emit_value(
                    flags,
                    rt.block_on(backend.cancel_queue(queue_id)),
                    |value| {
                        let cancelled = value
                            .get("cancelled")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        println!(
                            "  {} {}",
                            ui::dim("queue cancel"),
                            ui::dim(if cancelled {
                                "removed"
                            } else {
                                "not found (already gone?)"
                            })
                        );
                    },
                );
            }
            // The daemon keys the queue by the exact project directory the run
            // was started with, so a relative --dir must resolve the same way.
            let queue_dir = match flags.dir.as_deref() {
                Some(dir) => match validate_dir(dir) {
                    Ok(dir) => Some(dir),
                    Err(error) => return fail(flags, &error),
                },
                None => None,
            };
            emit_value(
                flags,
                rt.block_on(backend.queue(queue_dir.as_deref())),
                |value| print_queue(value),
            )
        }
        "steer" => {
            let Some(session_id) = arg(1) else {
                return fail(flags, "usage: haru steer <session-id> <message…>");
            };
            let mut message = program
                .iter()
                .skip(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            if message.trim().is_empty() {
                use std::io::IsTerminal;
                // Only drain stdin when it is a pipe: on a terminal this would
                // wait for EOF instead of letting the usage line answer.
                if !std::io::stdin().is_terminal() {
                    message = stdin_prompt().unwrap_or_default();
                }
            }
            if message.trim().is_empty() {
                return fail(flags, "usage: haru steer <session-id> <message…>");
            }
            match rt.block_on(backend.steer(&session_id, &message)) {
                Ok(receipt) => {
                    if flags.json {
                        println!(
                            "{}",
                            serde_json::json!({
                                "steered": receipt.steered,
                                "status": receipt.status,
                                "session_id": receipt.session_id,
                                "steer_id": receipt.steer_id,
                                "reason": receipt.reason,
                            })
                        );
                    } else if receipt.delivered() {
                        println!(
                            "  {} {}",
                            ui::green("steer queued"),
                            ui::dim("delivered at the run's next turn boundary")
                        );
                    } else {
                        println!(
                            "  {} {}",
                            ui::red("steer not delivered"),
                            ui::dim(
                                receipt
                                    .reason
                                    .as_deref()
                                    .unwrap_or("the run had already stopped")
                            )
                        );
                    }
                    if receipt.delivered() {
                        0
                    } else {
                        1
                    }
                }
                Err(error) => fail(flags, &error.message),
            }
        }
        "approve" => {
            let Some(session_id) = arg(1) else {
                return fail(flags, "usage: haru approve <session-id> [approval-id]");
            };
            if let Some(approval_id) = arg(2) {
                return answer_approval(flags, rt, &backend, &session_id, &approval_id, true);
            }
            // Without an id, answer the one tool approval that is blocking the
            // run. Multiple approvals (or an approval plus a plan) are
            // ambiguous: the caller must name one.
            if let Ok(gates) = rt.block_on(backend.pending_gates(&session_id)) {
                let ids = gates.approval_ids();
                if ids.len() > 1 {
                    return fail(
                        flags,
                        &format!(
                            "{} tool approvals are pending ({}); pass one: haru approve {} <approval-id>",
                            ids.len(),
                            ids.join(", "),
                            session_id
                        ),
                    );
                }
                if let Some(approval_id) = ids.first() {
                    if gates.plan.is_some() {
                        return fail(
                            flags,
                            "both a tool approval and a plan are pending; pass the approval id or use haru reject-plan",
                        );
                    }
                    return answer_approval(flags, rt, &backend, &session_id, approval_id, true);
                }
            }
            plan_answer(flags, rt, &backend, &session_id, true)
        }
        "deny" => {
            let Some(session_id) = arg(1) else {
                return fail(flags, "usage: haru deny <session-id> [approval-id]");
            };
            if let Some(approval_id) = arg(2) {
                return answer_approval(flags, rt, &backend, &session_id, &approval_id, false);
            }
            if let Ok(gates) = rt.block_on(backend.pending_gates(&session_id)) {
                let ids = gates.approval_ids();
                if ids.len() > 1 {
                    return fail(
                        flags,
                        &format!(
                            "{} tool approvals are pending ({}); pass one: haru deny {} <approval-id>",
                            ids.len(),
                            ids.join(", "),
                            session_id
                        ),
                    );
                }
                if let Some(approval_id) = ids.first() {
                    let code =
                        answer_approval(flags, rt, &backend, &session_id, approval_id, false);
                    if gates.plan.is_some() && !flags.json {
                        println!(
                            "  {}",
                            ui::dim("a plan is still waiting: haru reject-plan <session>")
                        );
                    }
                    return code;
                }
            }
            plan_answer(flags, rt, &backend, &session_id, false)
        }
        "reject-plan" => {
            let Some(session_id) = arg(1) else {
                return fail(flags, "usage: haru reject-plan <session-id>");
            };
            plan_answer(flags, rt, &backend, &session_id, false)
        }
        "answer" => {
            let Some(session_id) = arg(1) else {
                return fail(
                    flags,
                    "usage: haru answer <session-id> [text|option numbers]",
                );
            };
            let pending = match rt.block_on(backend.pending_question(&session_id)) {
                Ok(Some(pending)) => pending,
                Ok(None) => {
                    return fail(
                        flags,
                        "no question is waiting for an answer in this session",
                    )
                }
                Err(error) => return fail(flags, &error.message),
            };
            let raw = program
                .iter()
                .skip(2)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            let raw = raw.trim().to_string();
            if raw.is_empty() {
                print_question_card(&pending);
                return 0;
            }
            let answer = match compose_question_answer(&pending, &raw) {
                Ok(answer) => answer,
                Err(error) => return fail(flags, &error),
            };
            let request = answer_request(config, flags, answer, Some(pending.question_id));
            emit_value(
                flags,
                rt.block_on(backend.answer_question(&session_id, &request)),
                |value| {
                    let follow_up = value_text(value, &["follow_up_session_id"]);
                    println!(
                        "  {} {}",
                        ui::green("answer sent"),
                        ui::dim(format!("{session_id} · follow-up {follow_up}"))
                    );
                },
            )
        }
        "skills" => {
            let dir = match resolve_dir(flags, config) {
                Ok(dir) => dir,
                Err(error) => return fail(flags, &error),
            };
            emit_value(flags, rt.block_on(backend.skills(&dir)), |value| {
                print_skills(value);
            })
        }
        "cancel" | "abort" => {
            let Some(session_id) = arg(1) else {
                return fail(flags, "usage: haru cancel <session-id>");
            };
            emit_value(flags, rt.block_on(backend.abort_run(&session_id)), |_| {
                println!(
                    "  {} {}",
                    ui::green("cancel requested"),
                    ui::dim(&session_id)
                )
            })
        }
        "memory" => {
            let query = program
                .iter()
                .skip(1)
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            let limit = flags.limit.unwrap_or(10);
            emit_value(
                flags,
                rt.block_on(backend.memory_shared(&query, limit)),
                |value| print_memory(value),
            )
        }
        _ => fail(flags, &format!("unknown command '{command}' · haru help")),
    }
}

/// Approve or deny one tool approval and print the daemon's resolution.
fn answer_approval(
    flags: &Flags,
    rt: &tokio::runtime::Runtime,
    backend: &client::Backend,
    session_id: &str,
    approval_id: &str,
    approved: bool,
) -> i32 {
    emit_value(
        flags,
        rt.block_on(backend.resolve_approval(session_id, approval_id, approved)),
        |_| {
            println!(
                "  {} {}",
                ui::green(if approved {
                    "tool approval granted"
                } else {
                    "tool approval denied"
                }),
                ui::dim(format!("{session_id} · {approval_id}"))
            );
        },
    )
}

/// Approve or reject the plan gate (the original `haru approve` behaviour).
fn plan_answer(
    flags: &Flags,
    rt: &tokio::runtime::Runtime,
    backend: &client::Backend,
    session_id: &str,
    approve: bool,
) -> i32 {
    let result = if approve {
        rt.block_on(backend.approve_plan(session_id))
    } else {
        rt.block_on(backend.reject_plan(session_id))
    };
    match result {
        Ok(_) => {
            if flags.json {
                println!(
                    "{}",
                    serde_json::json!({
                        "approved": approve,
                        "rejected": !approve,
                        "settled": false,
                        "session_id": session_id,
                    })
                );
            } else {
                println!(
                    "  {} {}",
                    ui::green(if approve {
                        "plan approved"
                    } else {
                        "plan rejected"
                    }),
                    ui::dim(session_id)
                );
            }
            0
        }
        Err(error) if client::plan_already_settled(&error) => {
            // The gate already settled (daemon auto-approve, expiry, or a
            // race with the desktop): the plan is not waiting.
            if flags.json {
                println!(
                    "{}",
                    if approve {
                        serde_json::json!({ "approved": false, "settled": true, "session_id": session_id })
                    } else {
                        serde_json::json!({ "rejected": false, "settled": true, "session_id": session_id })
                    }
                );
            } else {
                println!(
                    "  {} {}",
                    ui::dim("plan already settled"),
                    ui::dim(session_id)
                );
            }
            0
        }
        Err(error) => fail(flags, &error.message),
    }
}

fn answer_request(
    config: &GlobalConfig,
    flags: &Flags,
    answer: String,
    question_id: Option<String>,
) -> client::AnswerRequest {
    let connected = config.is_connected();
    client::AnswerRequest {
        answer,
        question_id,
        provider: flags
            .provider
            .clone()
            .or_else(|| connected.then(|| config.provider.id.clone())),
        model: flags
            .model
            .clone()
            .or_else(|| connected.then(|| config.provider.model.clone())),
        endpoint_url: connected.then(|| config.provider.endpoint.clone()),
        api_key: config.resolved_api_key(),
    }
}

/// A flat list of option numbers: `1`, `2,4`, or `2 4`. `None` means the input
/// is a free-text answer.
fn parse_option_numbers(raw: &str) -> Option<Vec<usize>> {
    let mut numbers = Vec::new();
    for part in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        if part.is_empty() {
            continue;
        }
        let number = part.parse::<usize>().ok()?;
        numbers.push(number);
    }
    (!numbers.is_empty()).then_some(numbers)
}

fn answers_text(questions: &[client::QuestionItem], picks: &[Vec<String>]) -> String {
    let lines: Vec<String> = questions
        .iter()
        .enumerate()
        .map(|(index, item)| {
            format!(
                "{}. {}\n   {}",
                index + 1,
                item.question,
                picks[index].join(", ")
            )
        })
        .collect();
    format!("Answers:\n{}", lines.join("\n"))
}

/// Turn option numbers (global, in card order) or free text into the answer
/// message. Numbered answers are shaped exactly like the desktop card's
/// `answerText`, so the model sees one format from both surfaces.
pub(crate) fn compose_question_answer(
    pending: &client::PendingQuestion,
    raw: &str,
) -> Result<String, String> {
    let Some(numbers) = parse_option_numbers(raw) else {
        let options_only = pending
            .questions
            .iter()
            .any(|item| !item.options.is_empty() && !item.allow_other);
        if options_only {
            return Err(
                "this question is options-only; answer with option numbers (e.g. 1 or 2,3)"
                    .to_string(),
            );
        }
        return Ok(raw.to_string());
    };
    let flat: Vec<(usize, usize)> = pending
        .questions
        .iter()
        .enumerate()
        .flat_map(|(question, item)| (0..item.options.len()).map(move |option| (question, option)))
        .collect();
    let mut picks: Vec<Vec<String>> = vec![Vec::new(); pending.questions.len()];
    for number in numbers {
        let Some((question, option)) = flat.get(number.saturating_sub(1)).copied() else {
            return Err(format!(
                "option {number} does not exist (1..{})",
                flat.len()
            ));
        };
        let value = pending.questions[question].options[option].clone();
        if picks[question].contains(&value) {
            continue;
        }
        if !pending.questions[question].multi_select && !picks[question].is_empty() {
            return Err(format!("question {} accepts one option", question + 1));
        }
        picks[question].push(value);
    }
    for (index, item) in pending.questions.iter().enumerate() {
        if !item.options.is_empty() && picks[index].is_empty() {
            return Err(format!("question {} needs an option", index + 1));
        }
    }
    Ok(answers_text(&pending.questions, &picks))
}

fn print_question_card(pending: &client::PendingQuestion) {
    if let Some(header) = &pending.header {
        println!("  {}", ui::bold(header));
    }
    let width = ui::width();
    let palette = ui::palette();
    let mut number = 1usize;
    for item in &pending.questions {
        let mut body = vec![item.question.clone()];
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
        for line in ui::card_lines("question", &body, width, palette) {
            println!("{line}");
        }
    }
    if !pending.answerable {
        println!(
            "  {}",
            ui::red(
                pending
                    .blocked_reason
                    .as_deref()
                    .unwrap_or("this question cannot be answered")
            )
        );
    }
    println!(
        "  {}",
        ui::dim(format!(
            "answer: haru answer {} <option numbers|text>",
            pending.session_id
        ))
    );
}

fn print_skills(value: &serde_json::Value) {
    let skills = value
        .get("skills")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if skills.is_empty() {
        println!("  {}", ui::dim("no skills discovered for this project"));
        return;
    }
    for skill in &skills {
        println!(
            "  {} {} {}",
            ui::accent(&value_text(skill, &["name"])),
            ui::dim(&value_text(skill, &["source"])),
            ui::dim(&value_text(skill, &["trust"]))
        );
        let description = client::truncate_chars(&value_text(skill, &["description"]), 100);
        if !description.is_empty() {
            println!("    {}", ui::dim(&description));
        }
    }
}

fn print_threads(value: &serde_json::Value) {
    let threads = value
        .get("threads")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if threads.is_empty() {
        println!("  {}", ui::dim("no threads yet — run `haru \"prompt\"`"));
        return;
    }
    for thread in &threads {
        let id = value_text(thread, &["thread_id", "id"]);
        let status = value_text(thread, &["status"]);
        let prompt = client::truncate_chars(&value_text(thread, &["latest_prompt", "prompt"]), 64);
        println!(
            "  {} {} {}",
            ui::accent(&id),
            ui::dim(&status),
            ui::dim(prompt)
        );
        println!("    {}", ui::dim(format!("resume: haru resume {id}")));
    }
}

fn print_thread(value: &serde_json::Value) {
    println!(
        "  {} {}",
        ui::dim("thread"),
        ui::bold(value_text(value, &["thread_id"]))
    );
    if let Some(dir) = value.get("project_dir").and_then(|v| v.as_str()) {
        println!("  {} {}", ui::dim("project"), dir);
    }
    if let Some(status) = value.get("status").and_then(|v| v.as_str()) {
        println!("  {} {}", ui::dim("status"), status);
    }
    if let Some(prompt) = value.get("latest_prompt").and_then(|v| v.as_str()) {
        println!(
            "  {} {}",
            ui::dim("latest"),
            client::truncate_chars(prompt, 120)
        );
    }
    if let Some(runs) = value.get("runs").and_then(|v| v.as_array()) {
        println!("  {} {}", ui::dim("runs"), runs.len());
        for run in runs {
            let prompt =
                client::truncate_chars(&value_text(run, &["prompt", "latest_prompt", "title"]), 80);
            let status = value_text(run, &["status"]);
            if !prompt.is_empty() || !status.is_empty() {
                println!("    {} {}", ui::dim(&status), prompt);
            }
        }
    }
    if let Some(files) = value.get("files_changed").and_then(|v| v.as_array()) {
        if !files.is_empty() {
            println!("  {}", ui::bold("files changed"));
            for file in files {
                println!(
                    "    {} {}",
                    ui::dim(value_text(file, &["action"])),
                    value_text(file, &["path"])
                );
            }
        }
    }
    println!(
        "  {}",
        ui::dim(format!(
            "resume: haru resume {}",
            value_text(value, &["thread_id"])
        ))
    );
}

/// Quick status of whichever backend answered: the daemon's
/// `/api/v1/status` object (version, threads, runs, queue, paired clients) or
/// the remote server's health + auth summary.
fn print_status(value: &serde_json::Value) {
    let mut printed = 0usize;
    for field in [
        "version",
        "threads",
        "runs",
        "queue",
        "paired_clients",
        "authenticated",
    ] {
        let Some(field_value) = value.get(field) else {
            continue;
        };
        if field_value.is_null() {
            continue;
        }
        let text = match field_value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        println!("  {} {}", ui::dim(field), text);
        printed += 1;
    }
    if let Some(server) = value.get("server") {
        if let Some(listen) = server.get("listen_addr").and_then(|v| v.as_str()) {
            if !listen.is_empty() {
                println!("  {} {}", ui::dim("listen"), listen);
            }
        }
        if let Some(console) = server.get("remote_console").and_then(|v| v.as_str()) {
            if !console.is_empty() {
                println!("  {} {}", ui::dim("console"), console);
            }
        }
        if let Some(lan) = server.get("lan_url").and_then(|v| v.as_str()) {
            println!("  {} {}", ui::dim("lan"), lan);
        }
    }
    if let Some(health) = value.get("health") {
        if let Some(version) = health.get("version").and_then(|v| v.as_str()) {
            println!("  {} {}", ui::dim("server version"), version);
        }
        if let Some(sessions) = health.get("sessions").and_then(|v| v.as_u64()) {
            println!("  {} {}", ui::dim("sessions"), sessions);
        }
    }
    if printed == 0 {
        println!("  {}", ui::dim("status: no details returned"));
    }
}

fn print_runs(value: &serde_json::Value) {
    let runs = value
        .get("runs")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if runs.is_empty() {
        println!("  {}", ui::dim("no runs yet"));
        return;
    }
    for run in &runs {
        println!(
            "  {} {} {}",
            ui::accent(value_text(run, &["session_id", "id"])),
            ui::dim(value_text(run, &["status"])),
            ui::dim(client::truncate_chars(
                &value_text(run, &["prompt", "title"]),
                72
            ))
        );
    }
}

/// Plain-text endpoint output (`task-artifact`, `task-diff`): print it, or
/// write it to `out_path` when one was given. `--json` stays one parseable
/// object on stdout.
fn emit_text(
    flags: &Flags,
    result: Result<String, client::ApiError>,
    out_path: Option<&str>,
    label: &str,
) -> i32 {
    match result {
        Ok(text) => {
            if let Some(path) = out_path {
                if let Err(error) = std::fs::write(path, &text) {
                    return fail(flags, &format!("write {path}: {error}"));
                }
                if flags.json {
                    println!(
                        "{}",
                        serde_json::json!({
                            "ok": true,
                            "kind": label,
                            "path": path,
                            "bytes": text.len(),
                        })
                    );
                } else {
                    println!(
                        "  {} {}",
                        ui::green("saved"),
                        ui::dim(format!("{path} · {} bytes", text.len()))
                    );
                }
            } else if flags.json {
                println!(
                    "{}",
                    serde_json::json!({ "ok": true, "kind": label, "text": text })
                );
            } else {
                print!("{text}");
                if !text.ends_with('\n') {
                    println!();
                }
            }
            0
        }
        Err(error) => fail(flags, &error.message),
    }
}

fn print_tasks(value: &serde_json::Value) {
    let tasks = value.as_array().cloned().unwrap_or_default();
    if tasks.is_empty() {
        println!("  {}", ui::dim("no tasks on the server"));
        return;
    }
    for task in &tasks {
        println!(
            "  {} {} {} {}",
            ui::accent(value_text(task, &["id"])),
            ui::dim(value_text(task, &["kind"])),
            ui::dim(value_text(task, &["status"])),
            ui::dim(client::truncate_chars(
                &value_text(task, &["goal", "title"]),
                64
            ))
        );
    }
}

fn print_queue(value: &serde_json::Value) {
    let queue = value
        .get("queue")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if queue.is_empty() {
        println!("  {}", ui::dim("queue is empty"));
        return;
    }
    for entry in &queue {
        println!(
            "  {} {} {}",
            ui::accent(value_text(entry, &["id", "queue_id", "session_id"])),
            ui::dim(value_text(entry, &["status", "state"])),
            ui::dim(client::truncate_chars(
                &value_text(entry, &["prompt", "title", "goal"]),
                72
            ))
        );
    }
    println!("  {}", ui::dim("cancel one: haru queue --cancel <id>"));
}

fn print_memory(value: &serde_json::Value) {
    let entries = value
        .as_array()
        .cloned()
        .or_else(|| value.get("entries").and_then(|v| v.as_array().cloned()))
        .unwrap_or_default();
    if entries.is_empty() {
        println!("  {}", ui::dim("no approved shared memories match"));
        return;
    }
    for entry in &entries {
        let title = value_text(entry, &["title", "name"]);
        let body = client::truncate_chars(&value_text(entry, &["body", "content", "text"]), 200);
        if !title.is_empty() {
            println!("  {}", ui::bold(&title));
        }
        if !body.is_empty() {
            println!("    {}", ui::dim(&body));
        }
    }
}

fn connect_command(flags: &Flags) -> i32 {
    let args = connect::ConnectArgs {
        provider: flags.provider.clone(),
        model: flags.model.clone(),
        key: flags.key.clone(),
        endpoint: flags.endpoint.clone(),
        no_test: flags.no_test,
    };
    let result = if flags.json {
        connect::run_json(args)
    } else {
        connect::run(args)
    };
    match result {
        Ok(()) => 0,
        Err(error) => fail(flags, &error),
    }
}

fn telemetry_command(
    rt: &tokio::runtime::Runtime,
    config: &mut GlobalConfig,
    flags: &Flags,
    args: &[String],
) -> i32 {
    let command = args.first().map(String::as_str).unwrap_or("status");
    let result = match command {
        "status" => {
            if flags.json {
                telemetry_cmd::status_json()
            } else {
                telemetry_cmd::status()
            }
        }
        "summary" => {
            if flags.json {
                telemetry_cmd::print_summary_json(flags.days.unwrap_or(7))
            } else {
                telemetry_cmd::print_summary(flags.days.unwrap_or(7))
            }
        }
        "on" | "off" => {
            let enabled = command == "on";
            match haru_telemetry::Store::open(&haru_telemetry::default_db_path()) {
                Ok(store) => store.set_enabled(enabled).map(|()| {
                    if flags.json {
                        println!("{}", serde_json::json!({ "enabled": enabled }));
                    } else {
                        println!("  recording {}", if enabled { "on" } else { "off" });
                    }
                }),
                Err(error) => Err(error),
            }
        }
        "sync" => telemetry_cmd::sync(rt, config, flags.dry_run, flags.json),
        "remote" => {
            let action = args.get(1).map(String::as_str).unwrap_or("status");
            match action {
                "enable" => telemetry_cmd::enable(
                    flags.url.as_deref().unwrap_or(""),
                    flags.token.as_deref().unwrap_or(""),
                    config,
                    flags.json,
                ),
                "disable" => telemetry_cmd::disable(config, flags.json),
                "status" if flags.json => {
                    println!(
                        "{}",
                        serde_json::json!({
                            "remote": config.telemetry.remote,
                            "endpoint": config.telemetry.endpoint,
                            "last_sync_ms": config.telemetry.last_sync_ms,
                        })
                    );
                    Ok(())
                }
                "status" => {
                    println!(
                        "  {} {}",
                        ui::dim("remote telemetry"),
                        if config.telemetry.remote {
                            ui::green(&config.telemetry.endpoint)
                        } else {
                            ui::dim("off")
                        }
                    );
                    if config.telemetry.last_sync_ms > 0 {
                        println!(
                            "  {} {}",
                            ui::dim("last sync"),
                            haru_telemetry::format_ms(config.telemetry.last_sync_ms)
                        );
                    }
                    Ok(())
                }
                other => Err(format!("unknown telemetry remote command '{other}'")),
            }
        }
        other => Err(format!(
            "unknown telemetry command '{other}' · status | summary | on | off | sync | remote"
        )),
    };
    match result {
        Ok(()) => 0,
        Err(error) => fail(flags, &error),
    }
}

fn load_config_or_exit() -> GlobalConfig {
    GlobalConfig::load_or_init().unwrap_or_default()
}

fn resolve_dir(flags: &Flags, config: &GlobalConfig) -> Result<String, String> {
    if let Some(dir) = flags.dir.as_deref() {
        return validate_dir(dir);
    }
    if !config.defaults.dir.trim().is_empty() {
        if let Ok(dir) = validate_dir(&config.defaults.dir) {
            return Ok(dir);
        }
    }
    let cwd = std::env::current_dir().map_err(|e| format!("current directory: {e}"))?;
    Ok(cwd.display().to_string())
}

fn validate_dir(dir: &str) -> Result<String, String> {
    let path = std::path::Path::new(dir);
    if !path.is_dir() {
        return Err(format!("not a directory: {dir}"));
    }
    // `canonicalize` on Windows returns an extended-length `\\?\C:\...` path.
    // Passing that as the project dir would give the harness a second identity
    // for the same checkout, splitting its DB, threads and Vanta index. Use the
    // absolute form and strip the prefix.
    let absolute = std::path::absolute(path).map_err(|e| format!("{dir}: {e}"))?;
    Ok(strip_extended_prefix(&absolute.display().to_string()))
}

fn strip_extended_prefix(value: &str) -> String {
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    value.strip_prefix(r"\\?\").unwrap_or(value).to_string()
}

fn parse_args(
    args: &[String],
    flags: &mut Flags,
    positional: &mut Vec<String>,
) -> Result<(), String> {
    let mut index = 0;
    let mut rest_are_positional = false;
    while index < args.len() {
        let raw = args[index].as_str();
        if rest_are_positional {
            positional.push(raw.to_string());
            index += 1;
            continue;
        }
        if raw == "--" {
            rest_are_positional = true;
            index += 1;
            continue;
        }
        // `--flag=value` is accepted everywhere `--flag value` is.
        let (arg, inline_value) = match raw.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
            _ => (raw, None),
        };
        let value = |index: &mut usize| -> Result<String, String> {
            if let Some(inline) = &inline_value {
                return Ok(inline.clone());
            }
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value"))
        };
        match arg {
            "--dir" => flags.dir = Some(value(&mut index)?),
            "--worktree" => flags.worktree = Some(value(&mut index)?),
            "--limit" => {
                flags.limit = Some(
                    value(&mut index)?
                        .parse()
                        .map_err(|_| "--limit needs a number".to_string())?,
                )
            }
            "--cancel" => flags.cancel_queue = Some(value(&mut index)?),
            "--model" => flags.model = Some(value(&mut index)?),
            "--provider" => flags.provider = Some(value(&mut index)?),
            "--server" => flags.server = Some(value(&mut index)?),
            "--token" => flags.token = Some(value(&mut index)?),
            "--thread" => flags.thread = Some(value(&mut index)?),
            "--kind" => flags.kind = Some(value(&mut index)?),
            "--key" => flags.key = Some(value(&mut index)?),
            "--endpoint" => flags.endpoint = Some(value(&mut index)?),
            "--url" => flags.url = Some(value(&mut index)?),
            "--days" => {
                flags.days = Some(
                    value(&mut index)?
                        .parse()
                        .map_err(|_| "--days needs a number".to_string())?,
                )
            }
            "--apply" => flags.apply = true,
            "--local" => flags.local = true,
            "--remote" => flags.remote = true,
            "--standalone" | "--once" => flags.standalone = true,
            "--verify" => flags.verify = Some(value(&mut index)?),
            "--repo-url" => flags.repo_url = Some(value(&mut index)?),
            "--ref" | "--branch" => flags.git_ref = Some(value(&mut index)?),
            "--artifact-out" => flags.artifact_out = Some(value(&mut index)?),
            "--diff-out" => flags.diff_out = Some(value(&mut index)?),
            "--json" => flags.json = true,
            "--no-test" => flags.no_test = true,
            "--check" => flags.check = true,
            "--dry-run" => flags.dry_run = true,
            "--demo" => flags.demo = true,
            "--plain" | "--no-tui" => flags.plain = true,
            "--no-browser" => flags.no_browser = true,
            other if other.starts_with('-') => {
                return Err(format!("unknown option '{other}' · haru help"))
            }
            other => positional.push(other.to_string()),
        }
        index += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<(Flags, Vec<String>), String> {
        let args: Vec<String> = args.iter().map(|value| value.to_string()).collect();
        let mut flags = Flags::default();
        let mut positional = Vec::new();
        parse_args(&args, &mut flags, &mut positional)?;
        Ok((flags, positional))
    }

    #[test]
    fn options_and_the_prompt_are_separated() {
        let (flags, positional) =
            parse(&["--dir", "C:/work", "fix", "the", "build", "--apply"]).expect("parse");
        assert_eq!(flags.dir.as_deref(), Some("C:/work"));
        assert!(flags.apply);
        assert_eq!(positional, vec!["fix", "the", "build"]);
    }

    #[test]
    fn a_value_flag_without_a_value_is_an_error() {
        assert!(parse(&["--model"]).is_err());
        assert!(parse(&["--days", "seven"]).is_err());
        assert!(parse(&["--nope"]).is_err());
    }

    #[test]
    fn remote_and_local_are_independent_switches() {
        let (flags, _) =
            parse(&["--remote", "--server", "https://x", "--token", "t"]).expect("parse");
        assert!(flags.remote);
        assert!(!flags.local);
        assert_eq!(flags.server.as_deref(), Some("https://x"));
        assert_eq!(flags.token.as_deref(), Some("t"));
    }

    #[test]
    fn equals_form_and_double_dash_are_accepted() {
        let (flags, positional) =
            parse(&["--model=gpt-x", "--limit=3", "run", "--", "--not-a-flag"]).expect("parse");
        assert_eq!(flags.model.as_deref(), Some("gpt-x"));
        assert_eq!(flags.limit, Some(3));
        assert_eq!(positional, vec!["run", "--not-a-flag"]);
    }

    #[test]
    fn worktree_and_cancel_flags_parse() {
        let (flags, positional) =
            parse(&["queue", "--cancel", "q1", "--worktree", "C:/wt"]).expect("parse");
        assert_eq!(flags.cancel_queue.as_deref(), Some("q1"));
        assert_eq!(flags.worktree.as_deref(), Some("C:/wt"));
        assert_eq!(positional, vec!["queue"]);
    }

    #[test]
    fn resolve_dir_rejects_a_missing_path() {
        assert!(validate_dir("C:/definitely/not/here/haru").is_err());
    }

    #[test]
    fn extended_windows_prefixes_are_stripped() {
        assert_eq!(strip_extended_prefix(r"\\?\C:\work\haru"), r"C:\work\haru");
        assert_eq!(
            strip_extended_prefix(r"\\?\UNC\server\share\haru"),
            r"\\server\share\haru"
        );
        assert_eq!(strip_extended_prefix(r"C:\work\haru"), r"C:\work\haru");
    }

    fn question_pending() -> client::PendingQuestion {
        client::PendingQuestion {
            question_id: "q:s1:2".into(),
            session_id: "s1".into(),
            thread_id: "t1".into(),
            answerable: true,
            questions: vec![
                client::QuestionItem {
                    question: "Which DB?".into(),
                    options: vec!["SQLite".into(), "Postgres".into()],
                    ..Default::default()
                },
                client::QuestionItem {
                    question: "Which checks?".into(),
                    options: vec!["Lint".into(), "Tests".into()],
                    multi_select: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn option_numbers_parse_or_fall_back_to_text() {
        assert_eq!(parse_option_numbers("1"), Some(vec![1]));
        assert_eq!(parse_option_numbers("2,4"), Some(vec![2, 4]));
        assert_eq!(parse_option_numbers("1 3"), Some(vec![1, 3]));
        assert_eq!(parse_option_numbers("use postgres"), None);
        assert_eq!(
            parse_option_numbers("1, postgres"),
            None,
            "mixed input is text"
        );
        assert_eq!(parse_option_numbers(""), None);
    }

    #[test]
    fn answering_by_number_maps_to_option_text_in_card_order() {
        let pending = question_pending();
        let answer = compose_question_answer(&pending, "2,3,4").expect("answer");
        assert!(answer.contains("1. Which DB?\n   Postgres"), "{answer}");
        assert!(
            answer.contains("2. Which checks?\n   Lint, Tests"),
            "{answer}"
        );
        assert!(answer.starts_with("Answers:\n"), "{answer}");

        // One option per single-select question, one or more for multi-select.
        assert!(compose_question_answer(&pending, "1,2").is_err());
        assert!(compose_question_answer(&pending, "1").is_err());
        assert!(compose_question_answer(&pending, "9").is_err());
        assert!(compose_question_answer(&pending, "1,3,4").is_ok());
    }

    #[test]
    fn options_only_questions_refuse_free_text_but_allow_other_accepts_it() {
        let pending = question_pending();
        assert!(compose_question_answer(&pending, "use postgres").is_err());

        let mut open = pending.clone();
        for item in &mut open.questions {
            item.allow_other = true;
        }
        open.allow_other = true;
        assert_eq!(
            compose_question_answer(&open, "use postgres").unwrap(),
            "use postgres"
        );
    }
}
