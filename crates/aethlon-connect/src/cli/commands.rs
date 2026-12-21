//! Implementations of each CLI subcommand.

use std::io::{IsTerminal, Read, Write};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};
use url::Url;

use crate::auth::{default_device_name, enroll};
use crate::config::{
    ConnectorConfig, LocalState, delete_credentials, load_credentials, remove_daemon_info,
    remove_secure, save_credentials, save_state, state_path,
};
use crate::connector::{Connector, ConnectorStatus};
use crate::error::{Error, Result};
use crate::protocol::TunnelInfo;
use crate::transport::tls::build_tls_config;

use super::daemon::run_daemon;
use super::doctor::run_doctor;
use super::ipc::{daemon_is_running, ipc_call, validate_ipc_tunnel_id};

fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn parse_tunnel(value: Value) -> Result<TunnelInfo> {
    serde_json::from_value(value)
        .map_err(|e| Error::Protocol(format!("invalid tunnel payload: {e}")))
}

fn parse_tunnels(value: &Value) -> Result<Vec<TunnelInfo>> {
    let arr = value
        .get("tunnels")
        .cloned()
        .unwrap_or_else(|| Value::Array(vec![]));
    serde_json::from_value(arr).map_err(|e| Error::Protocol(format!("invalid tunnel list: {e}")))
}

fn relay_display(relay_url: &str) -> String {
    match Url::parse(relay_url) {
        Ok(u) => u[url::Position::BeforeHost..url::Position::AfterPort].to_string(),
        Err(_) => relay_url.to_string(),
    }
}

fn transport_display(relay_url: &str) -> &'static str {
    if relay_url.starts_with("https://") {
        "WSS / TLS"
    } else {
        "WS / plain HTTP (local testing)"
    }
}

fn status_display(state: &str) -> &'static str {
    match state {
        "online" => "Connected",
        "offline" => "Offline (connector reconnecting)",
        "revoked" => "Closed",
        _ => "Unknown",
    }
}

fn access_display(access: &str) -> String {
    let mut chars = access.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Private".to_string(),
    }
}

pub async fn cmd_login(
    json_output: bool,
    relay: Option<String>,
    name: Option<String>,
    token_stdin: bool,
    credential_stdin: bool,
) -> Result<()> {
    if daemon_is_running().await {
        return Err(Error::Config(
            "a connector daemon is running; stop it before logging in again".into(),
        ));
    }
    if credential_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| Error::Io(format!("read credential JSON from stdin: {e}")))?;
        #[derive(serde::Deserialize)]
        struct Issued {
            relay_url: String,
            device_id: String,
            #[serde(alias = "device_credential")]
            credential: String,
            #[serde(default)]
            device_name: Option<String>,
        }
        let issued: Issued = serde_json::from_str(&buf)
            .map_err(|e| Error::Config(format!("credential JSON is invalid: {e}")))?;
        let relay_url = crate::config::normalize_relay_url(&issued.relay_url)?;
        if !issued.device_id.starts_with("dev_") || !issued.credential.starts_with("acd_") {
            return Err(Error::Config(
                "credential JSON does not contain valid device credentials".into(),
            ));
        }
        let creds = crate::config::Credentials {
            relay_url,
            device_id: issued.device_id,
            credential: issued.credential,
            device_name: issued.device_name.or(name),
        };
        save_credentials(&creds)?;
        save_state(&state_path()?, &LocalState::default())?;
        if json_output {
            print_json(&json!({
                "logged_in": true,
                "relay_url": creds.relay_url,
                "device_id": creds.device_id,
                "device_name": creds.device_name,
            }))?;
        } else {
            println!("Stored Aleph-issued device credentials.");
            println!("Relay      {}", creds.relay_url);
            println!("Device     {}", creds.device_id);
            println!("Next: aethlon-connect run");
        }
        return Ok(());
    }
    let relay_url = match relay {
        Some(r) => r,
        None => {
            eprint!("Relay URL [https://relay.aethlon.xyz]: ");
            let _ = std::io::stderr().flush();
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            let line = line.trim().to_string();
            if line.is_empty() {
                "https://relay.aethlon.xyz".to_string()
            } else {
                line
            }
        }
    };
    let token = if token_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| Error::Io(format!("read enrollment token from stdin: {e}")))?;
        buf.trim().to_string()
    } else {
        if !std::io::stdin().is_terminal() {
            return Err(Error::Config(
                "stdin is not a terminal; pipe the token with --token-stdin".into(),
            ));
        }
        rpassword::prompt_password("Enrollment token (input hidden): ")
            .map_err(|e| Error::Io(format!("read enrollment token: {e}")))?
            .trim()
            .to_string()
    };
    if token.is_empty() {
        return Err(Error::Config("enrollment token is empty".into()));
    }
    let device_name = name.unwrap_or_else(default_device_name);
    let tls = build_tls_config()?;
    let creds = enroll(&tls, &relay_url, &token, &device_name).await?;
    save_credentials(&creds)?;
    save_state(&state_path()?, &LocalState::default())?;
    if json_output {
        print_json(&json!({
            "logged_in": true,
            "relay_url": creds.relay_url,
            "device_id": creds.device_id,
            "device_name": creds.device_name,
        }))?;
    } else {
        println!("Enrolled successfully.");
        println!("Relay      {}", creds.relay_url);
        println!("Device     {} ({})", creds.device_id, device_name);
        println!("Credentials stored with user-only permissions.");
        println!("Next: aethlon-connect run");
    }
    Ok(())
}

pub async fn cmd_run(ipc_port: u16) -> Result<()> {
    let creds = load_credentials()?;
    let cfg = ConnectorConfig::from_credentials(&creds)?;
    let connector = Connector::new(cfg)?;
    run_daemon(connector, ipc_port).await
}

pub async fn cmd_expose(
    json_output: bool,
    port: u16,
    name: Option<String>,
    detach: bool,
) -> Result<()> {
    if port == 0 {
        return Err(Error::Config("port must be between 1 and 65535".into()));
    }
    let value = ipc_call(
        "POST",
        "/ipc/expose",
        Some(json!({"local_port": port, "name": name})),
    )
    .await?;
    let tunnel = parse_tunnel(value)?;
    let relay = load_credentials()
        .map(|c| c.relay_url)
        .unwrap_or_else(|_| "unknown".into());
    if json_output {
        print_json(&json!({
            "tunnel_id": tunnel.id,
            "url": tunnel.url,
            "local_destination": tunnel.local_destination(),
            "status": status_display(&tunnel.state),
            "state": tunnel.state,
            "access": tunnel.access,
            "relay": relay,
            "transport": transport_display(&relay),
            "name": tunnel.name,
        }))?;
    } else {
        println!("Aethlon Connect.\n");
        println!("Tunnel established\n");
        println!("Status       {}", status_display(&tunnel.state));
        println!("Relay        {}", relay_display(&relay));
        println!("Local        {}", tunnel.local_destination());
        println!("Transport    {}", transport_display(&relay));
        println!("Access       {}", access_display(&tunnel.access));
        println!("URL          {}", tunnel.url);
        println!("Tunnel       {}", tunnel.id);
        if !detach {
            println!("\nPress Ctrl+C to exit the foreground session.");
        }
    }
    if detach {
        return Ok(());
    }
    if let Err(err) = tokio::signal::ctrl_c().await {
        return Err(Error::Io(format!("wait for interrupt: {err}")));
    }
    if !json_output {
        println!("\nClosing tunnel {}...", tunnel.id);
    }
    match ipc_call("POST", &format!("/ipc/tunnels/{}/close", tunnel.id), None).await {
        Ok(_) => {
            if !json_output {
                println!("Tunnel closed.");
            }
        }
        Err(err) => {
            eprintln!("warning: could not close tunnel: {err}");
        }
    }
    Ok(())
}

pub async fn cmd_list(json_output: bool) -> Result<()> {
    let value = ipc_call("GET", "/ipc/tunnels", None).await?;
    let tunnels = parse_tunnels(&value)?;
    if json_output {
        print_json(&json!({"tunnels": tunnels}))?;
        return Ok(());
    }
    if tunnels.is_empty() {
        println!("No tunnels registered. Use `aethlon-connect expose --port 3000`.");
        return Ok(());
    }
    let id_w = tunnels.iter().map(|t| t.id.len()).max().unwrap_or(2).max(2);
    let url_w = tunnels
        .iter()
        .map(|t| t.url.len())
        .max()
        .unwrap_or(3)
        .max(3);
    let local_w = tunnels
        .iter()
        .map(|t| t.local_destination().len())
        .max()
        .unwrap_or(5)
        .max(5);
    println!(
        "{:<id_w$}  {:<url_w$}  {:<local_w$}  {:<28}  {:<8}  NAME",
        "ID", "URL", "LOCAL", "STATUS", "ACCESS"
    );
    for t in tunnels {
        println!(
            "{:<id_w$}  {:<url_w$}  {:<local_w$}  {:<28}  {:<8}  {}",
            t.id,
            t.url,
            t.local_destination(),
            status_display(&t.state),
            access_display(&t.access),
            t.name
        );
    }
    Ok(())
}

pub async fn cmd_status(json_output: bool) -> Result<()> {
    let value = ipc_call("GET", "/ipc/status", None).await?;
    if json_output {
        print_json(&value)?;
        return Ok(());
    }
    let status: ConnectorStatus = serde_json::from_value(value)
        .map_err(|e| Error::Protocol(format!("invalid status payload: {e}")))?;
    println!("Aethlon Connect connector\n");
    println!("Status       {}", title_case(&status.status));
    println!("Relay        {}", relay_display(&status.relay_url));
    println!("Device       {}", status.device_id);
    println!("Version      {}", status.connector_version);
    println!("PID          {}", status.pid);
    println!("Tunnels      {}", status.tunnels);
    println!("Streams      {}", status.active_streams);
    if let Some(at) = &status.connected_at {
        println!("Connected    {at}");
    }
    println!("Reconnects   {}", status.reconnect_attempt);
    if let Some(err) = &status.last_error {
        println!("Last error   {err}");
    }
    Ok(())
}

pub async fn cmd_inspect(json_output: bool, tunnel_id: &str) -> Result<()> {
    validate_ipc_tunnel_id(tunnel_id)?;
    let value = ipc_call("GET", &format!("/ipc/tunnels/{tunnel_id}"), None).await?;
    let tunnel = parse_tunnel(value)?;
    if json_output {
        print_json(&tunnel)?;
        return Ok(());
    }
    println!("Aethlon Connect tunnel\n");
    println!("Tunnel       {}", tunnel.id);
    println!("URL          {}", tunnel.url);
    println!("Local        {}", tunnel.local_destination());
    println!("Status       {}", status_display(&tunnel.state));
    println!("Access       {}", access_display(&tunnel.access));
    println!("Name         {}", tunnel.name);
    println!("Created      {}", tunnel.created_at);
    if let Some(revoked) = &tunnel.revoked_at {
        println!("Revoked      {revoked}");
    }
    Ok(())
}

pub async fn cmd_close(json_output: bool, tunnel_id: &str) -> Result<()> {
    validate_ipc_tunnel_id(tunnel_id)?;
    let value = ipc_call("POST", &format!("/ipc/tunnels/{tunnel_id}/close"), None).await?;
    let tunnel = parse_tunnel(value)?;
    if json_output {
        print_json(&tunnel)?;
    } else {
        println!("Closed tunnel {} ({}).", tunnel.id, tunnel.url);
    }
    Ok(())
}

pub async fn cmd_doctor(json_output: bool, port: Option<u16>) -> Result<()> {
    let creds = load_credentials()?;
    let report = run_doctor(&creds, port).await?;
    if json_output {
        print_json(&report)?;
    } else {
        print!("{}", report.render_human());
    }
    if !report.ok {
        return Err(Error::Other(format!(
            "doctor found {} failing check(s)",
            report.failed
        )));
    }
    Ok(())
}

pub async fn cmd_logout(json_output: bool) -> Result<()> {
    let mut daemon_stopped = false;
    if daemon_is_running().await {
        let _ = ipc_call("POST", "/ipc/shutdown", None).await;
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if !daemon_is_running().await {
                daemon_stopped = true;
                break;
            }
        }
        if !daemon_stopped {
            return Err(Error::Other(
                "the connector daemon did not stop; stop it and run logout again".into(),
            ));
        }
    }
    delete_credentials()?;
    let _ = remove_secure(&state_path()?);
    let _ = remove_daemon_info();
    if json_output {
        print_json(&json!({"logged_out": true, "daemon_stopped": daemon_stopped}))?;
    } else {
        println!("Logged out. Local credentials, cached tunnels and daemon state were removed.");
        println!(
            "The device credential remains enrolled on the relay until an administrator revokes it."
        );
    }
    Ok(())
}

fn title_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}
