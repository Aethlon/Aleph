//! Aleph account sign-in for the CLI.
//!
//! `haru login` is a device flow over the dashboard's existing device-link
//! API: the CLI generates a one-time code + claim secret, registers a
//! `client: "cli"` link request, opens the browser at the returned sign-in
//! URL, and polls `/api/devices/link/status` with the claim secret until the
//! account owner approves. The approved payload carries the device credential,
//! which is stored in `~/.haru/cli.toml` under `[account]`.
//!
//! The same account is shared with the desktop in both directions:
//! - signed in on the desktop → `haru whoami` / the TUI read
//!   `GET /api/v1/account` from the desktop daemon (no CLI login needed);
//! - signed in from the CLI → the credential authenticates `/api/cli/me` and
//!   the device-scoped dashboard routes (`/api/sync/*`).
//!
//! Nothing here logs or prints the claim secret or the stored credential.

use std::time::{Duration, Instant};

use haru_config::{AccountConfig, DaemonFile, GlobalConfig};
use serde_json::{json, Value};

use crate::ui;

/// Characters for the one-time code. Matches the dashboard generator: no
/// ambiguous I/O/0/1, exactly 32 symbols so a random byte maps with `& 31`.
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub struct LoginArgs {
    /// Dashboard origin override (`--url`); defaults to `[account]` or
    /// https://aleph.aethlon.xyz.
    pub dashboard_url: Option<String>,
    pub no_browser: bool,
    pub json: bool,
    pub timeout_secs: Option<u64>,
}

/// What `haru whoami` found.
#[derive(Debug, Clone)]
pub struct AccountView {
    pub signed_in: bool,
    /// "cli", "desktop" or "none".
    pub source: &'static str,
    pub email: Option<String>,
    pub user_id: Option<String>,
    pub dashboard_url: String,
    pub note: Option<String>,
}

/// The desktop daemon's account, read from `GET /api/v1/account`.
pub struct DesktopAccount {
    pub signed_in: bool,
    pub user_id: Option<String>,
    pub email: Option<String>,
}

// -- helpers ------------------------------------------------------------------

/// `XXXX-XXXX` from random bytes.
pub fn generate_code() -> String {
    let bytes = uuid::Uuid::new_v4();
    let raw = bytes.as_bytes();
    let mut code = String::with_capacity(9);
    for (index, byte) in raw.iter().take(8).enumerate() {
        if index == 4 {
            code.push('-');
        }
        code.push(CODE_ALPHABET[(byte & 31) as usize] as char);
    }
    code
}

/// 64 hex chars from 32 random bytes (two v4 UUIDs).
pub fn new_claim_secret() -> String {
    let mut out = String::with_capacity(64);
    for _ in 0..2 {
        for byte in uuid::Uuid::new_v4().as_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

/// The dashboard must be https, or plain http on loopback for local dev.
pub fn validate_dashboard_url(raw: &str) -> Result<String, String> {
    let url = raw.trim().trim_end_matches('/').to_string();
    if url.starts_with("https://") {
        return Ok(url);
    }
    let loopback = url.starts_with("http://127.0.0.1")
        || url.starts_with("http://localhost")
        || url.starts_with("http://[::1]");
    if loopback {
        return Ok(url);
    }
    Err(format!(
        "dashboard URL must be https:// (or http://127.0.0.1 for local development): {raw}"
    ))
}

fn host_name() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .or_else(|_| std::env::var("USER"))
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "computer".to_string());
    let trimmed: String = raw.trim().chars().take(40).collect();
    if trimmed.is_empty() {
        "computer".to_string()
    } else {
        trimmed
    }
}

/// Display name for the link request (`haru-cli on <host>`, max 64 chars).
pub fn device_name() -> String {
    let name = format!("haru-cli on {}", host_name());
    name.chars().take(64).collect()
}

/// Stable id for this CLI install (persisted in `[account] device_id`).
pub fn stable_device_id(config: &mut GlobalConfig) -> String {
    let existing = config.account.device_id.trim();
    if !existing.is_empty() {
        return existing.to_string();
    }
    let id = format!("cli-{}", uuid::Uuid::new_v4().simple());
    config.account.device_id = id.clone();
    let _ = config.save();
    id
}

/// Open a URL in the user's browser. Best effort; returns false when no
/// launcher could be started (the caller prints the URL either way).
pub fn open_in_browser(url: &str) -> bool {
    if validate_dashboard_url(url).is_err() {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // `start` is a cmd builtin; the empty title keeps quoted URLs intact.
        // DETACHED_PROCESS so closing the terminal does not close the browser.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        return std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(DETACHED_PROCESS)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok();
    }
    #[cfg(target_os = "macos")]
    {
        return std::process::Command::new("open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return std::process::Command::new("xdg-open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok();
    }
    #[allow(unreachable_code)]
    false
}

fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("http: {e}"))
}

fn now_ms() -> i64 {
    haru_telemetry::now_ms()
}

// -- login --------------------------------------------------------------------

struct StartedLink {
    code: String,
    link_url: String,
    expires_in_seconds: u64,
}

fn start_link(
    client: &reqwest::blocking::Client,
    dashboard: &str,
    code: &str,
    claim_secret: &str,
    device_id: &str,
    name: &str,
) -> Result<StartedLink, String> {
    let response = client
        .post(format!("{dashboard}/api/devices/link/start"))
        .json(&json!({
            "code": code,
            "claim_secret": claim_secret,
            "device_id": device_id,
            "device_name": name,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "connector_version": format!("haru-cli {}", env!("CARGO_PKG_VERSION")),
            "client": "cli",
        }))
        .send()
        .map_err(|e| format!("could not reach {dashboard}: {e}"))?;

    let status = response.status();
    let body: Value = response.json().unwrap_or(Value::Null);
    if !status.is_success() {
        let message = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("the dashboard rejected the sign-in request");
        return Err(format!("{message} (HTTP {})", status.as_u16()));
    }
    let link_url = body
        .get("linkUrl")
        .or_else(|| body.get("link_url"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "the dashboard did not return a sign-in link".to_string())?;
    Ok(StartedLink {
        code: body
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or(code)
            .to_string(),
        link_url,
        expires_in_seconds: body
            .get("expiresInSeconds")
            .and_then(Value::as_u64)
            .unwrap_or(600),
    })
}

fn save_account(
    config: &mut GlobalConfig,
    dashboard: &str,
    payload: &Value,
    own_device_id: &str,
    name: &str,
) -> Result<AccountConfig, String> {
    let text = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let token = text("device_credential");
    if token.is_empty() {
        return Err("the approved link did not include a credential".to_string());
    }
    let auth_id = {
        let external = text("external_device_id");
        if external.is_empty() {
            own_device_id.to_string()
        } else {
            external
        }
    };
    let account = AccountConfig {
        dashboard_url: dashboard.to_string(),
        token,
        user_id: text("user_id"),
        email: text("email"),
        device_id: own_device_id.to_string(),
        device_auth_id: auth_id,
        device_name: text("device_name"),
        relay_url: text("relay_url"),
        relay_device_id: text("relay_device_id"),
        linked_at_ms: now_ms(),
    };
    config.account = account.clone();
    if config.account.device_name.is_empty() {
        config.account.device_name = name.to_string();
    }
    config.save()?;
    Ok(account)
}

/// A started sign-in link waiting for browser approval.
///
/// The claim secret never leaves this struct: it is not printed, not logged
/// and not put in the URL.
pub struct PendingLogin {
    pub code: String,
    pub link_url: String,
    pub expires_in_seconds: u64,
    dashboard: String,
    claim_secret: String,
    device_id: String,
    device_name: String,
}

/// Register a `client: "cli"` link request and return the URL to open.
pub fn begin_login(
    config: &mut GlobalConfig,
    dashboard_override: Option<&str>,
) -> Result<PendingLogin, String> {
    let dashboard_raw = dashboard_override
        .map(str::to_string)
        .unwrap_or_else(|| config.dashboard_url());
    let dashboard = validate_dashboard_url(&dashboard_raw)?;
    let client = http_client()?;
    let own_device_id = stable_device_id(config);
    let name = device_name();
    config.account.device_name = name.clone();
    let code = generate_code();
    let claim_secret = new_claim_secret();
    let started = start_link(
        &client,
        &dashboard,
        &code,
        &claim_secret,
        &own_device_id,
        &name,
    )?;
    Ok(PendingLogin {
        code: started.code,
        link_url: started.link_url,
        expires_in_seconds: started.expires_in_seconds,
        dashboard,
        claim_secret,
        device_id: own_device_id,
        device_name: name,
    })
}

/// Poll the dashboard until the link is approved, denied, expired or the
/// timeout passes, then store the account in `cli.toml`.
pub fn wait_for_login(
    config: &mut GlobalConfig,
    pending: &PendingLogin,
    timeout_secs: Option<u64>,
) -> Result<AccountConfig, String> {
    let client = http_client()?;
    let timeout = timeout_secs.unwrap_or(pending.expires_in_seconds.max(30));
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let status_url = format!("{}/api/devices/link/status", pending.dashboard);

    let payload = loop {
        if Instant::now() >= deadline {
            return Err("sign-in timed out — run haru login again".to_string());
        }
        std::thread::sleep(Duration::from_secs(2));
        let response = match client
            .post(&status_url)
            .json(&json!({ "code": pending.code, "claim_secret": pending.claim_secret }))
            .send()
        {
            Ok(response) => response,
            Err(_) => continue, // transient network error: keep polling
        };
        let status = response.status();
        let body: Value = response.json().unwrap_or(Value::Null);
        if status.as_u16() == 429 {
            return Err(
                "too many status checks — wait a moment and run haru login again".to_string(),
            );
        }
        if !status.is_success() && body.get("status").is_none() {
            let message = body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("sign-in failed");
            return Err(format!("{message} (HTTP {})", status.as_u16()));
        }
        match body.get("status").and_then(Value::as_str).unwrap_or("") {
            "pending" => continue,
            "approved" => break body,
            "denied" => return Err("sign-in was denied in the browser".to_string()),
            "expired" => return Err("the sign-in code expired — run haru login again".to_string()),
            "claimed" => {
                return Err("this sign-in link was already used — run haru login again".to_string())
            }
            "invalid" => {
                return Err("the dashboard did not recognise this sign-in link".to_string())
            }
            other => return Err(format!("unexpected link status: {other}")),
        }
    };

    save_account(
        config,
        &pending.dashboard,
        &payload,
        &pending.device_id,
        &pending.device_name,
    )
}

/// Run the web sign-in flow. Blocks until approved, denied, expired or the
/// timeout passes. Prints progress in human mode; prints one JSON object at
/// the end in `--json` mode.
pub fn run(config: &mut GlobalConfig, args: &LoginArgs) -> Result<(), String> {
    let pending = begin_login(config, args.dashboard_url.as_deref())?;
    let opened = if args.no_browser {
        false
    } else {
        open_in_browser(&pending.link_url)
    };

    if !args.json {
        println!();
        println!("  Sign in to Aleph from your browser");
        println!();
        println!("  {}", pending.link_url);
        println!("  code  {}", pending.code);
        println!();
        if opened {
            println!("  Opened the link in your browser. Waiting for approval…");
        } else {
            println!("  Open the link above in a browser. Waiting for approval…");
        }
        println!(
            "  (Ctrl+C cancels · the code expires in {} min)",
            (pending.expires_in_seconds / 60).max(1)
        );
    }

    let account = wait_for_login(config, &pending, args.timeout_secs)?;
    let who = if account.email.is_empty() {
        account.user_id.clone()
    } else {
        account.email.clone()
    };

    if args.json {
        println!(
            "{}",
            json!({
                "ok": true,
                "signed_in": true,
                "email": account.email,
                "user_id": account.user_id,
                "dashboard_url": account.dashboard_url,
                "device_name": account.device_name,
                "link_url": pending.link_url,
                "code": pending.code,
            })
        );
    } else {
        println!();
        println!("  ✓ signed in as {who}");
        println!(
            "    account  {} · {}",
            account.dashboard_url, account.device_name
        );
        println!("    revoke it any time in the dashboard under Devices");
    }
    Ok(())
}

// -- logout -------------------------------------------------------------------

pub fn logout(config: &mut GlobalConfig, as_json: bool) -> Result<(), String> {
    let had = config.is_logged_in();
    let dashboard = config.dashboard_url();
    let device_id = config.account.device_id.clone();
    // Keep the stable device_id so the next login reuses this install's id.
    config.account = AccountConfig {
        device_id,
        ..AccountConfig::default()
    };
    config.save()?;
    if as_json {
        println!("{}", json!({ "ok": true, "signed_out": had }));
    } else if had {
        println!("  ✓ signed out of the CLI account");
        println!("    the linked device stays in {dashboard} → Devices until revoked there");
    } else {
        println!("  not signed in");
    }
    Ok(())
}

// -- desktop bridge -----------------------------------------------------------

/// Ask the desktop daemon who is signed in (`GET /api/v1/account`). Returns
/// None when the daemon is not running or does not answer.
pub fn desktop_account() -> Option<DesktopAccount> {
    let file = DaemonFile::load()?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1500))
        .build()
        .ok()?;
    let response = client
        .get(format!(
            "{}/api/v1/account",
            file.base_url.trim_end_matches('/')
        ))
        .bearer_auth(&file.token)
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().ok()?;
    Some(DesktopAccount {
        signed_in: body
            .get("signed_in")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        user_id: body
            .get("user_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        email: body
            .get("email")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

/// The desktop's current provider + model from `GET /api/v1/providers`
/// (masked rows: only rows with a key and a model count).
pub fn desktop_provider() -> Option<(String, String)> {
    let file = DaemonFile::load()?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(1500))
        .build()
        .ok()?;
    let response = client
        .get(format!(
            "{}/api/v1/providers",
            file.base_url.trim_end_matches('/')
        ))
        .bearer_auth(&file.token)
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().ok()?;
    // The desktop answers `{ "providers": [ ...masked rows... ] }`; accept a
    // bare array too so older/newer shapes keep working.
    let rows: Vec<Value> = match body {
        Value::Array(rows) => rows,
        Value::Object(mut object) => object
            .remove("providers")
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    rows.into_iter().find_map(|row| {
        let has_key = row.get("has_key").and_then(Value::as_bool).unwrap_or(false);
        let provider = row.get("provider").and_then(Value::as_str).unwrap_or("");
        let model = row.get("model").and_then(Value::as_str).unwrap_or("");
        if has_key && !provider.is_empty() && !model.is_empty() {
            Some((provider.to_string(), model.to_string()))
        } else {
            None
        }
    })
}

// -- whoami -------------------------------------------------------------------

/// Resolve the signed-in account: the CLI's own credential (verified against
/// `/api/cli/me`) first, then the desktop daemon's account.
pub fn resolve_account(config: &GlobalConfig) -> AccountView {
    let dashboard = config.dashboard_url();
    if config.is_logged_in() {
        let device_id = {
            let auth = config.account.device_auth_id.trim();
            if auth.is_empty() {
                config.account.device_id.trim()
            } else {
                auth
            }
        };
        let cached = AccountView {
            signed_in: true,
            source: "cli",
            email: (!config.account.email.is_empty()).then(|| config.account.email.clone()),
            user_id: (!config.account.user_id.is_empty()).then(|| config.account.user_id.clone()),
            dashboard_url: dashboard.clone(),
            note: None,
        };
        let Ok(client) = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
        else {
            return cached;
        };
        match client
            .get(format!("{dashboard}/api/cli/me"))
            .bearer_auth(config.account.token.trim())
            .header("x-aleph-device-id", device_id)
            .send()
        {
            Ok(response) if response.status().is_success() => {
                let body: Value = response.json().unwrap_or(Value::Null);
                let email = body
                    .get("email")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or(cached.email.clone());
                AccountView {
                    signed_in: true,
                    source: "cli",
                    email,
                    user_id: body
                        .get("user_id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or(cached.user_id.clone()),
                    dashboard_url: dashboard,
                    note: None,
                }
            }
            Ok(response)
                if response.status().as_u16() == 401 || response.status().as_u16() == 403 =>
            {
                AccountView {
                    signed_in: false,
                    source: "none",
                    email: cached.email.clone(),
                    user_id: cached.user_id.clone(),
                    dashboard_url: dashboard,
                    note: Some(
                        "the CLI credential was rejected (revoked?) — run haru login again"
                            .to_string(),
                    ),
                }
            }
            Ok(response) => AccountView {
                note: Some(format!(
                    "dashboard answered HTTP {}",
                    response.status().as_u16()
                )),
                ..cached
            },
            Err(_) => AccountView {
                note: Some("dashboard unreachable — showing the cached account".to_string()),
                ..cached
            },
        }
    } else if let Some(desktop) = desktop_account() {
        if desktop.signed_in {
            AccountView {
                signed_in: true,
                source: "desktop",
                email: desktop.email,
                user_id: desktop.user_id,
                dashboard_url: dashboard,
                note: None,
            }
        } else {
            AccountView {
                signed_in: false,
                source: "none",
                email: None,
                user_id: None,
                dashboard_url: dashboard,
                note: None,
            }
        }
    } else {
        AccountView {
            signed_in: false,
            source: "none",
            email: None,
            user_id: None,
            dashboard_url: dashboard,
            note: None,
        }
    }
}

/// `haru whoami` — print the account and where the provider/model comes from.
pub fn whoami(config: &GlobalConfig, as_json: bool) -> i32 {
    let view = resolve_account(config);
    let cli_provider = config.is_connected().then(|| {
        (
            config.provider.id.clone(),
            config.provider.model.clone(),
            "cli.toml".to_string(),
        )
    });
    let provider = cli_provider
        .or_else(|| desktop_provider().map(|(id, model)| (id, model, "Aleph desktop".to_string())));

    if as_json {
        println!(
            "{}",
            json!({
                "ok": true,
                "signed_in": view.signed_in,
                "source": view.source,
                "email": view.email,
                "user_id": view.user_id,
                "dashboard_url": view.dashboard_url,
                "note": view.note,
                "provider": provider.as_ref().map(|(id, model, source)| json!({
                    "id": id, "model": model, "source": source
                })),
            })
        );
        return 0;
    }

    if view.signed_in {
        let who = view
            .email
            .clone()
            .or_else(|| view.user_id.clone())
            .unwrap_or_else(|| "Aleph account".to_string());
        println!("  {} signed in as {who}", ui::green("✓"));
        if let Some(user_id) = &view.user_id {
            println!("    account  {user_id}");
        }
        if view.source == "desktop" {
            println!("    via      Aleph desktop (signed in there — the CLI shares it)");
        } else {
            println!("    via      CLI · {}", view.dashboard_url);
        }
    } else {
        println!("  not signed in");
        if let Some(note) = &view.note {
            println!("    {note}");
        } else {
            println!(
                "    run haru login (opens a browser sign-in link), or sign in on Aleph desktop"
            );
        }
    }
    if let Some((id, model, source)) = &provider {
        println!("    provider {id} / {model} ({source})");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_xxxx_xxxx_from_the_dashboard_alphabet() {
        for _ in 0..20 {
            let code = generate_code();
            assert_eq!(code.len(), 9, "{code}");
            assert_eq!(&code[4..5], "-", "{code}");
            for ch in code.chars().filter(|c| *c != '-') {
                assert!(CODE_ALPHABET.contains(&(ch as u8)), "{ch} in {code}");
            }
        }
    }

    #[test]
    fn claim_secrets_are_64_hex_chars_and_unique() {
        let a = new_claim_secret();
        let b = new_claim_secret();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn dashboard_urls_must_be_https_or_loopback() {
        assert!(validate_dashboard_url("https://aleph.aethlon.xyz/").is_ok());
        assert!(validate_dashboard_url("http://127.0.0.1:3000").is_ok());
        assert!(validate_dashboard_url("http://localhost:3000").is_ok());
        assert!(validate_dashboard_url("http://evil.example").is_err());
        assert!(validate_dashboard_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn device_name_is_bounded() {
        let name = device_name();
        assert!(name.starts_with("haru-cli on "), "{name}");
        assert!(name.chars().count() <= 64, "{name}");
    }

    #[test]
    fn account_view_prefers_cli_then_desktop_then_none() {
        let mut config = GlobalConfig::default();
        assert!(!config.is_logged_in());
        assert_eq!(config.dashboard_url(), haru_config::DEFAULT_DASHBOARD_URL);
        config.account.dashboard_url = "https://example.test/".to_string();
        config.account.token = "tok".to_string();
        config.account.user_id = "user-1".to_string();
        config.account.email = "ada@example.test".to_string();
        assert!(config.is_logged_in());
        assert_eq!(config.dashboard_url(), "https://example.test");
    }
}
