//! Room-only text transport. The client never receives an executable tool.
use crate::swarm::llm::{ToolCallPayload, TurnResult, UsagePayload};
use serde_json::Value;
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

pub const ID: &str = "crew-local-claude";

pub fn resolve(model: Option<&str>) -> Result<crate::provider_store::ResolvedTurn, String> {
    let model = model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("sonnet");
    if !model.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        || model.len() > 80
    {
        return Err("Choose a Claude model name (sonnet, opus or haiku).".into());
    }
    Ok(crate::provider_store::ResolvedTurn {
        provider: ID.into(),
        model: model.into(),
        url: String::new(),
        api_key: None,
    })
}

fn client() -> Result<Command, String> {
    let path = dirs::home_dir()
        .ok_or("Missing home directory")?
        .join(".local/bin")
        .join(if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        });
    if !path.is_absolute() || !path.is_file() {
        return Err("Install the native Claude Code client in ~/.local/bin.".into());
    }
    let mut cmd = Command::from(crate::proc::hidden_cmd_os(path.as_os_str()));
    #[cfg(windows)]
    {
        cmd.creation_flags(crate::proc::CREATE_NO_WINDOW);
    }
    cmd.current_dir(std::env::temp_dir())
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("ANTHROPIC_") || name.starts_with("CLAUDE_") || name == "CLAUDECODE" {
            cmd.env_remove(key);
        }
    }
    Ok(cmd)
}

pub async fn turn(
    model: &str,
    system: &str,
    prompt: &str,
    history: &[Value],
    tools: Option<&[Value]>,
) -> Result<TurnResult, String> {
    let model = resolve(Some(model))?.model;
    let status = tokio::time::timeout(
        Duration::from_secs(15),
        client()?.args(["auth", "status", "--json"]).output(),
    )
    .await
    .map_err(|_| "Claude sign-in check timed out")?
    .map_err(|_| "Cannot launch Claude Code")?;
    let auth: Value = serde_json::from_slice(&status.stdout).unwrap_or_default();
    if !status.status.success() || auth["loggedIn"] != true || auth["authMethod"] != "claude.ai" {
        return Err("Sign in with your Claude account using claude auth login.".into());
    }
    let mut child = client()?.args(["--print","--safe-mode","--strict-mcp-config",
        "--disable-slash-commands","--no-session-persistence","--tools","","--output-format","json",
        "--model",model.as_str(),"--system-prompt","Return one JSON object with explanation, optional tool_call or tool_calls, findings, summary when finished, and done. Follow the requested content format inside explanation. Only propose tool calls as JSON; never execute tools."])
        .stdin(Stdio::piped()).spawn().map_err(|_| "Cannot start Claude Code in text-only mode")?;
    let tool_schemas = tools.unwrap_or_default();
    let tool_note = if tool_schemas.is_empty() {
        "No tools are available this turn. Do not propose a tool call; return done:true."
    } else {
        "Tool schemas (propose calls only):"
    };
    let input = format!(
        "{system}\n\nConversation history:\n{}\n\nCurrent turn:\n{prompt}\n\n{tool_note}\n{}",
        serde_json::to_string(history).map_err(|_| "Invalid conversation history")?,
        serde_json::to_string(tool_schemas).map_err(|_| "Invalid tool schemas")?,
    );
    child
        .stdin
        .take()
        .ok_or("Missing Claude input")?
        .write_all(input.as_bytes())
        .await
        .map_err(|_| "Claude Code refused text input")?;
    let output = child
        .wait_with_output()
        .await
        .map_err(|_| "Claude Code stopped")?;
    if !output.status.success() {
        return Err(
            "Claude Code failed. Check sign-in, usage limits and --safe-mode support.".into(),
        );
    }
    decode(
        serde_json::from_slice(&output.stdout).map_err(|_| "Invalid Claude response")?,
        tools.unwrap_or_default(),
    )
}

fn decode(reply: Value, tools: &[Value]) -> Result<TurnResult, String> {
    if reply["is_error"] != false
        || reply["subtype"] != "success"
        || reply["num_turns"].as_u64().is_some_and(|turns| turns != 1)
    {
        return Err("Expected a single successful Claude response".into());
    }
    let body = match &reply["result"] {
        Value::String(text) => crate::swarm::llm::parse_structured_envelope(text),
        Value::Object(_) => Some(reply["result"].clone()),
        _ => None,
    }
    .ok_or("Expected an ARK response envelope")?;
    let requested_done = body["done"].as_bool().unwrap_or(false);
    let explanation = body["explanation"].as_str().unwrap_or_default();
    let mut requested_calls: Vec<&Value> = Vec::new();
    if !body["tool_call"].is_null() {
        requested_calls.push(&body["tool_call"]);
    }
    if let Some(calls) = body["tool_calls"].as_array() {
        requested_calls.extend(calls);
    }
    let mut tool_calls = Vec::new();
    for value in requested_calls {
        let call: ToolCallPayload =
            serde_json::from_value(value.clone()).map_err(|_| "Invalid tool request")?;
        if !call.arguments.is_object() || !tools.iter().any(|t| t["name"] == call.name.as_str()) {
            return Err("Claude requested an unavailable tool".into());
        }
        tool_calls.push(call);
    }
    // A tool call must run before completion, matching ARK's provider parser.
    let done = requested_done && tool_calls.is_empty();
    let u = &reply["usage"];
    let cached_tokens = u["cache_read_input_tokens"].as_u64().unwrap_or_default();
    let prompt_tokens = u["input_tokens"].as_u64().unwrap_or_default()
        + cached_tokens
        + u["cache_creation_input_tokens"]
            .as_u64()
            .unwrap_or_default();
    let completion_tokens = u["output_tokens"].as_u64().unwrap_or_default();
    let truncated = matches!(
        reply["stop_reason"].as_str(),
        Some("max_tokens") | Some("length")
    );
    Ok(TurnResult {
        explanation: explanation.into(),
        tool_calls,
        done,
        summary: body["summary"].as_str().map(str::to_owned),
        findings: serde_json::from_value(body["findings"].clone()).unwrap_or_default(),
        usage: Some(UsagePayload {
            prompt_tokens,
            completion_tokens,
            cached_tokens,
            total_tokens: prompt_tokens + completion_tokens,
        }),
        reasoning_content: None,
        sources: vec![],
        truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn local_response_requires_one_turn_and_visible_schema() {
        let mut reply = json!({"is_error":false,"subtype":"success","num_turns":1,
            "result":json!({"explanation":"Reading","done":false,"tool_call":{"name":"view_file","arguments":{"path":"src"}}}).to_string()});
        assert!(decode(reply.clone(), &[]).is_err());
        let tools = [json!({"name":"view_file"})];
        assert_eq!(decode(reply.clone(), &tools).unwrap().tool_calls.len(), 1);
        reply["num_turns"] = json!(2);
        assert!(decode(reply, &tools).is_err());
        assert_eq!(resolve(None).unwrap().model, "sonnet");
        assert_eq!(resolve(Some("opus")).unwrap().model, "opus");
        assert!(resolve(Some("--tools")).is_err());
        let final_reply = json!({"is_error":false,"subtype":"success","num_turns":1,
            "result":json!({"explanation":"Done","done":true}).to_string()});
        let decoded = decode(final_reply, &tools).unwrap();
        assert!(decoded.done);
        assert!(decoded.tool_calls.is_empty());
    }
}
