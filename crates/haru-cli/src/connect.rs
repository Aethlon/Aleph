//! `haru connect` - connect a model from the terminal.
//!
//! Writes `~/.haru/cli.toml`. The desktop imports the provider into its
//! encrypted store on the next launch; CLI runs use it immediately. The key is
//! never echoed and is never printed back beyond a masked preview.

use std::io::{self, Write};
use std::time::Duration;

use haru_config::{preset, GlobalConfig, ProviderPreset, PRESETS};
use serde_json::json;

use crate::ui;

pub struct ConnectArgs {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub key: Option<String>,
    pub endpoint: Option<String>,
    pub no_test: bool,
}

/// What a successful connect saved. Never includes the key.
pub struct Connected {
    pub provider: String,
    pub model: String,
    pub endpoint: String,
    /// Provider probe outcome when one ran (`--no-test` leaves it `None`).
    pub probe: Option<Result<String, String>>,
}

pub fn run(args: ConnectArgs) -> Result<(), String> {
    let connected = configure(&args, false)?;
    println!(
        "  {} {}",
        ui::green("connected"),
        ui::bold(format!("{} / {}", connected.provider, connected.model))
    );
    println!(
        "  {}",
        ui::dim(format!("saved to {}", haru_config::config_path().display()))
    );
    if sync_to_desktop() {
        println!(
            "  {}",
            ui::dim("synced to Aleph desktop — it uses this provider and model right away")
        );
    } else {
        println!(
            "  {}",
            ui::dim("the desktop imports this provider on its next launch")
        );
    }
    println!("  {} {}", ui::dim("start:"), ui::accent("haru"));
    Ok(())
}

/// Push the just-saved `cli.toml` provider into a running Aleph desktop via
/// the loopback daemon, so the change is live without restarting the app.
/// Best effort: false when the desktop is not running or has its own key.
fn sync_to_desktop() -> bool {
    let Some(file) = haru_config::DaemonFile::load() else {
        return false;
    };
    let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(2500))
        .build()
    else {
        return false;
    };
    match client
        .post(format!(
            "{}/api/v1/providers/import-cli",
            file.base_url.trim_end_matches('/')
        ))
        .bearer_auth(&file.token)
        .send()
    {
        Ok(response) if response.status().is_success() => response
            .json::<serde_json::Value>()
            .ok()
            .and_then(|body| body.get("imported").and_then(serde_json::Value::as_bool))
            .unwrap_or(false),
        _ => false,
    }
}

/// `haru connect --json`: exactly one JSON object on stdout, never prose or
/// prompts (the provider, model and endpoint must be passed as flags).
pub fn run_json(args: ConnectArgs) -> Result<(), String> {
    let connected = configure(&args, true)?;
    let probe = match connected.probe {
        None => serde_json::Value::Null,
        Some(Ok(detail)) => json!({ "ok": true, "detail": detail }),
        Some(Err(error)) => json!({ "ok": false, "error": error }),
    };
    println!(
        "{}",
        json!({
            "connected": true,
            "provider": connected.provider,
            "model": connected.model,
            "endpoint": connected.endpoint,
            "config_path": haru_config::config_path().display().to_string(),
            "probe": probe,
        })
    );
    Ok(())
}

fn configure(args: &ConnectArgs, json: bool) -> Result<Connected, String> {
    let mut config = GlobalConfig::load_or_init()?;
    if json && args.provider.is_none() {
        return Err(
            "--json needs --provider (there is no interactive menu in JSON mode)".to_string(),
        );
    }
    if json && args.model.is_none() {
        return Err("--json needs --model".to_string());
    }
    let preset = match args.provider.as_deref() {
        Some(id) => Some(resolve_preset(id, args)?),
        None => Some(pick_provider()?),
    };
    let preset: &ProviderPreset = preset.expect("preset");
    let provider_id = if args.provider.is_some() && preset.id == "custom" {
        args.provider
            .clone()
            .unwrap_or_else(|| "custom".to_string())
    } else {
        preset.id.to_string()
    };

    let endpoint = if preset.id == "custom" {
        match args.endpoint.clone() {
            Some(value) if !value.trim().is_empty() => value.trim().to_string(),
            _ if json => return Err("--json needs --endpoint for a custom provider".to_string()),
            _ => prompt("Endpoint (base URL or full /chat/completions): ")?,
        }
    } else {
        preset.endpoint.to_string()
    };
    if endpoint.trim().is_empty() {
        return Err("an endpoint is required for a custom provider".to_string());
    }

    let model = match args.model.clone() {
        Some(value) if !value.trim().is_empty() => value.trim().to_string(),
        _ => pick_model(preset)?,
    };
    if model.is_empty() {
        return Err("a model id is required".to_string());
    }

    let key = match args.key.clone() {
        Some(value) if !value.trim().is_empty() => value.trim().to_string(),
        _ if json => read_key_for_json()?,
        _ => {
            println!("  {} {}", ui::dim("key"), ui::dim(preset.key_hint));
            read_key_hidden()?
        }
    };
    if key.is_empty() {
        return Err("an API key is required".to_string());
    }

    let probe = if args.no_test {
        None
    } else {
        let result = test_provider(&provider_id, &endpoint, &key, &model);
        if !json {
            print!("  {} ", ui::dim("testing"));
            let _ = io::stdout().flush();
            match &result {
                Ok(detail) => println!("{} {}", ui::green("ok"), ui::dim(detail)),
                Err(error) => println!(
                    "{} {}",
                    ui::yellow("warning"),
                    ui::dim(crate::client::redact(error, &[&key]))
                ),
            }
            println!();
        }
        Some(match result {
            Ok(detail) => Ok(detail),
            Err(error) => Err(crate::client::redact(&error, &[&key])),
        })
    };

    config.provider.id = provider_id.clone();
    config.provider.model = model.clone();
    config.provider.endpoint = endpoint.clone();
    config.provider.api_key = key;
    config.provider.api_key_env.clear();
    config.save()?;

    Ok(Connected {
        provider: provider_id,
        model,
        endpoint,
        probe,
    })
}

fn resolve_preset(id: &str, args: &ConnectArgs) -> Result<&'static ProviderPreset, String> {
    if let Some(found) = preset(id) {
        return Ok(found);
    }
    // An unknown id with an explicit endpoint is a valid custom provider.
    if args.endpoint.is_some() {
        return preset("custom").ok_or_else(|| "custom preset missing".to_string());
    }
    Err(format!(
        "unknown provider '{id}'. Known: {}",
        PRESETS.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")
    ))
}

fn pick_provider() -> Result<&'static ProviderPreset, String> {
    println!();
    println!("  {} connect a model", ui::accent("haru"));
    println!("{}", ui::rule());
    for (index, preset) in PRESETS.iter().enumerate() {
        println!(
            "  {} {}  {}",
            ui::dim(format!("{:>2}", index + 1)),
            ui::bold(preset.label),
            ui::dim(preset.id)
        );
    }
    println!();
    let choice = prompt("Provider [1]: ")?;
    let index = if choice.trim().is_empty() {
        0
    } else {
        choice
            .trim()
            .parse::<usize>()
            .map_err(|_| "enter the number next to a provider".to_string())?
            .checked_sub(1)
            .ok_or_else(|| "enter the number next to a provider".to_string())?
    };
    PRESETS
        .get(index)
        .ok_or_else(|| "no provider at that number".to_string())
}

fn pick_model(preset: &ProviderPreset) -> Result<String, String> {
    if preset.models.is_empty() {
        return prompt("Model id: ");
    }
    println!();
    for (index, model) in preset.models.iter().enumerate() {
        println!("  {} {}", ui::dim(format!("{:>2}", index + 1)), model);
    }
    println!("  {} {}", ui::dim(" c"), "custom");
    let choice = prompt(&format!("Model [{}]: ", preset.models[0]))?;
    let choice = choice.trim();
    if choice.is_empty() {
        return Ok(preset.models[0].to_string());
    }
    if choice.eq_ignore_ascii_case("c") {
        return prompt("Model id: ");
    }
    if let Ok(index) = choice.parse::<usize>() {
        if let Some(model) = preset.models.get(index.saturating_sub(1)) {
            return Ok(model.to_string());
        }
    }
    // A typed id is a model the catalog may not list yet; accept it.
    Ok(choice.to_string())
}

fn prompt(label: &str) -> Result<String, String> {
    print!("  {}{} ", ui::dim("›"), label);
    let _ = io::stdout().flush();
    let mut line = String::new();
    let read = io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("read input: {e}"))?;
    if read == 0 {
        return Err(
            "input closed (stdin EOF); for non-interactive use pass --provider, --model, --key and --endpoint"
                .to_string(),
        );
    }
    Ok(line.trim().to_string())
}

/// Read the API key without echoing it on a terminal. With piped stdin the
/// hidden prompt cannot work (there is no TTY to hide input on), so read a
/// line instead — scripts should prefer `api_key_env` in cli.toml.
fn read_key_hidden() -> Result<String, String> {
    use std::io::IsTerminal;
    if !io::stdin().is_terminal() {
        let mut line = String::new();
        let read = io::stdin()
            .read_line(&mut line)
            .map_err(|e| format!("read key: {e}"))?;
        if read == 0 {
            return Err(
                "no API key: stdin is closed; pass --key or set api_key_env in ~/.haru/cli.toml"
                    .to_string(),
            );
        }
        return Ok(line.trim().to_string());
    }
    rpassword::prompt_password("  API key (hidden): ")
        .map_err(|e| format!("read key: {e}"))
        .map(|value| value.trim().to_string())
}

/// JSON mode has no prompt: accept the key from piped stdin, or refuse. The
/// key is never echoed either way.
fn read_key_for_json() -> Result<String, String> {
    use std::io::IsTerminal;
    if io::stdin().is_terminal() {
        return Err("no API key: pass --key (JSON mode does not prompt)".to_string());
    }
    let mut line = String::new();
    let read = io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("read key: {e}"))?;
    if read == 0 {
        return Err("no API key: stdin is closed; pass --key".to_string());
    }
    Ok(line.trim().to_string())
}

/// One tiny provider call. It proves the key, endpoint and model id agree; it
/// deliberately does not stream or retry. A failed probe is a warning, not a
/// save failure, because a provider may be temporarily down.
fn test_provider(provider: &str, endpoint: &str, key: &str, model: &str) -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|e| format!("http: {e}"))?;
    if provider == "anthropic" {
        let url = if endpoint.ends_with("/messages") {
            endpoint.to_string()
        } else {
            format!("{}/v1/messages", endpoint.trim_end_matches('/'))
        };
        let response = client
            .post(url)
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model": model,
                "max_tokens": 8,
                "messages": [{ "role": "user", "content": "Reply with OK" }]
            }))
            .send()
            .map_err(|e| format!("request: {e}"))?;
        return check_status(response, "anthropic", key);
    }
    let url = if endpoint.contains("/chat/completions") {
        endpoint.to_string()
    } else {
        format!("{}/chat/completions", endpoint.trim_end_matches('/'))
    };
    let response = client
        .post(url)
        .bearer_auth(key)
        .json(&json!({
            "model": model,
            "max_tokens": 8,
            "messages": [{ "role": "user", "content": "Reply with OK" }]
        }))
        .send()
        .map_err(|e| format!("request: {e}"))?;
    check_status(response, provider, key)
}

fn check_status(
    response: reqwest::blocking::Response,
    provider: &str,
    key: &str,
) -> Result<String, String> {
    let status = response.status();
    if status.is_success() {
        return Ok(format!("{provider} answered"));
    }
    let body = response.text().unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| {
                    error
                        .get("message")
                        .and_then(|m| m.as_str())
                        .or_else(|| error.as_str())
                })
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.chars().take(160).collect());
    let detail = crate::client::redact(&detail, &[key]);
    Err(format!("HTTP {status}: {detail}"))
}
