//! `haru doctor` - one screen that answers "why won't it run?".

use haru_config::{DaemonFile, GlobalConfig};
use haru_telemetry::Store;
use serde_json::json;

use crate::client::{find_desktop, Desktop, Remote};
use crate::ui;

pub fn run(rt: &tokio::runtime::Runtime, config: &GlobalConfig, as_json: bool) -> i32 {
    let daemon_file = DaemonFile::load();
    let daemon_probe = rt.block_on(async {
        match &daemon_file {
            Some(file) => match Desktop::new(file.base_url.clone(), file.token.clone()) {
                Ok(desktop) => {
                    let probe = desktop.probe().await;
                    if probe.auth_rejected() && desktop.refresh_token() {
                        desktop.probe().await
                    } else {
                        probe
                    }
                }
                Err(error) => crate::client::Probe::Unreachable(crate::client::ApiError::new(
                    crate::client::ApiErrorKind::Transport,
                    error,
                )),
            },
            None => crate::client::Probe::Unreachable(crate::client::ApiError::new(
                crate::client::ApiErrorKind::Transport,
                "no daemon file (~/.haru/daemon.json) — Aleph desktop has not been started yet",
            )),
        }
    });
    let daemon_healthy = daemon_probe.healthy();
    let remote_url = crate::client::non_empty(&config.remote.url).or_else(|| {
        std::env::var("HARU_SERVER_URL")
            .ok()
            .and_then(|v| crate::client::non_empty(&v))
    });
    let remote_token = crate::client::non_empty(&config.remote.token)
        .or_else(|| std::env::var("HARU_SERVER_TOKEN").ok());
    let (remote_probe, remote_authed) = rt.block_on(async {
        match (&remote_url, &remote_token) {
            (Some(url), Some(token)) => match Remote::new(url.clone(), token.clone()) {
                Ok(remote) => {
                    let probe = remote.probe().await;
                    let authed = if probe.healthy() {
                        remote.authenticated().await
                    } else {
                        None
                    };
                    (probe, authed)
                }
                Err(error) => (
                    crate::client::Probe::Unreachable(crate::client::ApiError::new(
                        crate::client::ApiErrorKind::Transport,
                        error,
                    )),
                    None,
                ),
            },
            _ => (
                crate::client::Probe::Unreachable(crate::client::ApiError::new(
                    crate::client::ApiErrorKind::Transport,
                    "no remote server configured",
                )),
                None,
            ),
        }
    });
    let remote_healthy = remote_probe.healthy();
    // A reachable server whose token is rejected is not a usable backend.
    let remote_ready = remote_healthy && remote_authed != Some(false);
    let ready = daemon_healthy || remote_ready;
    let desktop = find_desktop();
    let key = config.resolved_api_key();
    let telemetry = Store::open(&haru_telemetry::default_db_path())
        .and_then(|store| store.status())
        .ok();
    let account = crate::login::resolve_account(config);
    let background = crate::background::running();
    let background_ready = background.is_some();
    // `ready` was computed before the background worker was probed; include it
    // here so a running worker counts as a usable backend.
    let ready = ready || background_ready;

    if as_json {
        let value = json!({
            "cli_version": env!("CARGO_PKG_VERSION"),
            "config": {
                "path": haru_config::config_path().display().to_string(),
                "exists": haru_config::config_path().exists(),
                "connected": config.is_connected(),
                "provider": config.provider.id,
                "model": config.provider.model,
                "endpoint": config.provider.endpoint,
                "key": key.as_deref().map(ui::mask_key),
            },
            "desktop": {
                "exe": desktop.as_ref().map(|p| p.display().to_string()),
                "daemon_file": daemon_file.as_ref().map(|f| f.base_url.clone()),
                "daemon_file_version": daemon_file.as_ref().map(|f| f.version.clone()),
                "daemon_token_present": daemon_file.as_ref().map(|f| !f.token.trim().is_empty()),
                "healthy": daemon_healthy,
                "auth_rejected": daemon_probe.auth_rejected(),
                "error": daemon_probe.error(),
                "version": daemon_probe_value(&daemon_probe).and_then(|v| v.get("version").and_then(|x| x.as_str()).map(str::to_string)),
                "threads": daemon_probe_u64(&daemon_probe, "threads"),
                "runs": daemon_probe_u64(&daemon_probe, "runs"),
                "queue": daemon_probe_u64(&daemon_probe, "queue"),
                "paired_clients": daemon_probe_u64(&daemon_probe, "paired_clients"),
            },
            "remote": {
                "url": remote_url,
                "has_token": remote_token.is_some(),
                "healthy": remote_healthy,
                "authenticated": remote_authed,
                "error": remote_probe.error(),
            },
            "ready": ready,
            "account": {
                "signed_in": account.signed_in,
                "source": account.source,
                "email": account.email,
                "user_id": account.user_id,
                "dashboard_url": account.dashboard_url,
                "note": account.note,
            },
            "background": {
                "running": background_ready,
                "base_url": background.as_ref().map(|f| f.base_url.clone()),
                "pid": background.as_ref().map(|f| f.pid),
            },
            "telemetry": telemetry.map(|status| json!({
                "enabled": status.enabled,
                "events": status.events,
                "schema_version": status.schema_version,
            })),
            "update": {
                "feed": config.update.feed,
            }
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
    } else {
        println!();
        println!("  {} {}", ui::accent("haru doctor"), ui::dim("diagnostics"));
        println!("{}", ui::rule());
        section("config");
        line(
            haru_config::config_path().exists(),
            &format!("{}", haru_config::config_path().display()),
        );
        line(config.is_connected(), "model connected");
        println!(
            "    {} {}",
            ui::dim("cli version"),
            env!("CARGO_PKG_VERSION")
        );
        if config.is_connected() {
            println!(
                "    {} {}",
                ui::dim("provider"),
                format!("{} / {}", config.provider.id, config.provider.model)
            );
            println!(
                "    {} {}",
                ui::dim("endpoint"),
                if config.provider.endpoint.is_empty() {
                    "provider default"
                } else {
                    &config.provider.endpoint
                }
            );
            println!(
                "    {} {}",
                ui::dim("key"),
                key.as_deref()
                    .map(ui::mask_key)
                    .unwrap_or_else(|| "-".to_string())
            );
        } else {
            println!("    {}", ui::dim("connect one: haru connect"));
        }

        section("account");
        if account.signed_in {
            let who = account
                .email
                .clone()
                .or_else(|| account.user_id.clone())
                .unwrap_or_else(|| "Aleph account".to_string());
            line(true, &format!("signed in as {who}"));
            if account.source == "desktop" {
                println!("    {} Aleph desktop (shared with the CLI)", ui::dim("via"));
            } else {
                println!("    {} CLI · {}", ui::dim("via"), account.dashboard_url);
            }
        } else {
            line(false, "signed in");
            if let Some(note) = &account.note {
                println!("    {}", ui::dim(note));
            } else {
                println!(
                    "    {} haru login (web sign-in link) or sign in on Aleph desktop",
                    ui::dim("sign in:")
                );
            }
        }

        section("backend");
        line(daemon_healthy, "desktop daemon reachable");
        if let Some(file) = &daemon_file {
            println!("    {} {}", ui::dim("url"), file.base_url);
        }
        if daemon_probe.auth_rejected() {
            println!(
                "    {} {}",
                ui::red("token rejected"),
                ui::dim("restart Aleph desktop to mint a new daemon token, then retry")
            );
        } else if !daemon_healthy {
            if let Some(error) = daemon_probe.error() {
                println!("    {} {}", ui::dim("daemon"), ui::dim(error));
            }
        }
        if let Some(version) = daemon_probe_value(&daemon_probe)
            .and_then(|v| v.get("version").and_then(|x| x.as_str()))
        {
            println!("    {} {}", ui::dim("daemon version"), version);
        }
        if daemon_healthy {
            let count = |key: &str| daemon_probe_u64(&daemon_probe, key);
            if let (Some(threads), Some(runs), Some(queue), Some(paired)) = (
                count("threads"),
                count("runs"),
                count("queue"),
                count("paired_clients"),
            ) {
                println!(
                    "    {} {} threads · {} runs · {} queued · {} paired clients",
                    ui::dim("daemon"),
                    threads,
                    runs,
                    queue,
                    paired
                );
            }
        }
        println!(
            "    {} {}",
            ui::dim("desktop"),
            desktop
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|| "not found (set HARU_DESKTOP)".to_string())
        );
        line(background_ready, "background runner reachable");
        if let Some(file) = &background {
            println!(
                "    {} {} · pid {} · keeps runs going after the CLI or desktop exits",
                ui::dim("url"),
                file.base_url,
                file.pid
            );
        } else {
            println!(
                "    {}",
                ui::dim("haru background start (detached task runner)")
            );
        }
        line(remote_healthy, "remote server reachable");
        if remote_healthy && remote_authed == Some(false) {
            println!(
                "    {} {}",
                ui::red("token rejected"),
                ui::dim(
                    "the remote server is up but HARU_SERVER_TOKEN / [remote] token does not match"
                )
            );
        } else if !remote_healthy {
            if let Some(error) = remote_probe.error() {
                if remote_url.is_some() {
                    println!("    {} {}", ui::dim("remote"), ui::dim(error));
                }
            }
        }
        if let Some(url) = &remote_url {
            println!(
                "    {} {} · token {}",
                ui::dim("url"),
                url,
                if remote_token.is_some() {
                    "present"
                } else {
                    "missing"
                }
            );
        }

        section("telemetry");
        match &telemetry {
            Some(status) => {
                println!(
                    "    {} {} · {} events · schema v{}",
                    ui::dim("local"),
                    if status.enabled { "on" } else { "off" },
                    ui::commas(status.events),
                    status.schema_version
                );
            }
            None => println!("    {}", ui::dim("database not created yet")),
        }
        println!(
            "    {} {}",
            ui::dim("remote"),
            if config.telemetry.remote {
                format!("on · {}", config.telemetry.endpoint)
            } else {
                "off (opt-in)".to_string()
            }
        );

        section("update");
        println!(
            "    {} {}",
            ui::dim("feed"),
            if config.update.feed.trim().is_empty() {
                "not configured".to_string()
            } else {
                config.update.feed.clone()
            }
        );
        println!();
        if ready {
            println!(
                "  {} {}",
                ui::green("ready"),
                ui::dim("run `haru` to start a session")
            );
        } else {
            println!(
                "  {} {}",
                ui::yellow("not ready"),
                ui::dim("start the desktop once, or configure [remote] in ~/.haru/cli.toml")
            );
        }
        println!();
    }

    if ready {
        0
    } else {
        1
    }
}

fn daemon_probe_value(probe: &crate::client::Probe) -> Option<&serde_json::Value> {
    match probe {
        crate::client::Probe::Healthy(value) => Some(value),
        _ => None,
    }
}

fn daemon_probe_u64(probe: &crate::client::Probe, key: &str) -> Option<u64> {
    daemon_probe_value(probe)?
        .get(key)
        .and_then(|value| value.as_u64())
}

fn section(title: &str) {
    println!();
    println!("  {}", ui::bold(title));
}

fn line(ok: bool, label: &str) {
    if ok {
        println!("  {} {}", ui::green("✓"), label);
    } else {
        println!("  {} {}", ui::red("✗"), label);
    }
}
