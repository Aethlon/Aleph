use crate::lsp::lsp_send_request;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

use super::types::{
    CodeAction, CompletionItem, CompletionTextEdit, SignatureHelp, TextEdit, WorkspaceEdit,
};

// ── Code Action storage ───────────────────────────────────────────────────────
// Stores the last-fetched code actions per server so `apply_code_action` can
// reference them by index without the client re-sending the full action payload.

type LastCodeActions = std::collections::HashMap<String, Vec<Value>>;

static LAST_CODE_ACTIONS: once_cell::sync::Lazy<Arc<Mutex<LastCodeActions>>> =
    once_cell::sync::Lazy::new(|| Arc::new(Mutex::new(std::collections::HashMap::new())));

#[tauri::command]
pub async fn lsp_code_actions(
    server_id: String,
    uri: String,
    line: u32,
    character: u32,
    diagnostics: Vec<Value>,
) -> Result<Vec<CodeAction>, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": uri },
        "range": {
            "start": { "line": line, "character": character },
            "end": { "line": line, "character": character }
        },
        "context": {
            "diagnostics": diagnostics,
            "triggerKind": 2  // Invoked
        }
    });

    let result =
        lsp_send_request(server_id.clone(), "textDocument/codeAction".into(), params).await?;

    // LSP code action response can be a mixed array of Command | CodeAction
    let actions_raw = match result {
        Value::Array(ref items) => items.clone(),
        _ => return Ok(Vec::new()),
    };

    // Cache raw actions for apply_code_action
    {
        let mut cache = LAST_CODE_ACTIONS.lock();
        cache.insert(server_id, actions_raw.clone());
    }

    let mut actions = Vec::new();
    for item in &actions_raw {
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let kind = item
            .get("kind")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let is_preferred = item
            .get("isPreferred")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let command = item
            .get("command")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        // Extract diagnostic messages from the action
        let diag_msgs: Vec<String> = item
            .get("diagnostics")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|d| d.get("message").and_then(|m| m.as_str()))
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default();

        actions.push(CodeAction {
            title,
            kind,
            diagnostics: diag_msgs,
            is_preferred,
            command,
        });
    }

    Ok(actions)
}

#[tauri::command]
pub async fn lsp_apply_code_action(
    server_id: String,
    action_index: usize,
) -> Result<Option<WorkspaceEdit>, String> {
    let raw_actions = {
        let cache = LAST_CODE_ACTIONS.lock();
        cache.get(&server_id).cloned()
    };

    let actions =
        raw_actions.ok_or_else(|| "No code actions cached for this server".to_string())?;
    let action = actions
        .get(action_index)
        .ok_or_else(|| format!("Code action index {} out of range", action_index))?;

    // If the action has an `edit` field, return it directly
    if let Some(edit) = action.get("edit") {
        return Ok(Some(parse_workspace_edit(edit)));
    }

    // If the action has a `command`, execute it
    if let Some(_cmd) = action.get("command") {
        // Execute the command via workspace/executeCommand
        let command = action.get("command").and_then(|c| c.as_str()).unwrap_or("");
        let arguments = action
            .get("arguments")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let result = lsp_send_request(
            server_id,
            "workspace/executeCommand".into(),
            serde_json::json!({
                "command": command,
                "arguments": arguments
            }),
        )
        .await?;

        // Some commands return a WorkspaceEdit as result
        if result.is_object() && result.get("changes").is_some() {
            return Ok(Some(parse_workspace_edit(&result)));
        }
    }

    Ok(None)
}

#[tauri::command]
pub async fn lsp_completion(
    server_id: String,
    uri: String,
    line: u32,
    character: u32,
) -> Result<Vec<CompletionItem>, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character },
        "context": { "triggerKind": 1 }
    });

    let result = lsp_send_request(server_id, "textDocument/completion".into(), params).await?;

    // Completion result can be a CompletionList or an array of CompletionItems
    let items = match result {
        Value::Object(ref obj) => obj
            .get("items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default(),
        Value::Array(ref arr) => arr.clone(),
        _ => return Ok(Vec::new()),
    };

    let completions = items
        .iter()
        .map(|item| CompletionItem {
            label: item
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            kind: item.get("kind").and_then(|v| v.as_u64()).map(|v| v as u32),
            detail: item
                .get("detail")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            documentation: item.get("documentation").map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Object(o) => o
                    .get("value")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                _ => v.to_string(),
            }),
            insert_text: item
                .get("textEdit")
                .and_then(|te| te.get("newText"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    item.get("insertText")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                }),
            // Carried through rather than dropped. Each of these was previously
            // read off the server's response and discarded here, which is why
            // snippet placeholders landed at the wrong offsets, auto-import
            // suggestions lost their edits, and the editor's ordering beat the
            // server's on a large project.
            text_edit: item.get("textEdit").and_then(|te| {
                let new_text = te.get("newText").and_then(|v| v.as_str())?.to_string();
                // An `insert`/`replace` pair is the InsertReplaceEdit shape, and
                // `replace` is the one an editor should honour.
                let range = te
                    .get("range")
                    .cloned()
                    .or_else(|| te.get("replace").cloned())?;
                Some(CompletionTextEdit { new_text, range })
            }),
            additional_text_edits: match item.get("additionalTextEdits") {
                Some(Value::Array(a)) if !a.is_empty() => Some(a.clone()),
                _ => None,
            },
            sort_text: item
                .get("sortText")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            filter_text: item
                .get("filterText")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            insert_text_format: item
                .get("insertTextFormat")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32),
            preselect: item.get("preselect").and_then(|v| v.as_bool()),
        })
        .collect();

    Ok(completions)
}

#[tauri::command]
pub async fn lsp_signature_help(
    server_id: String,
    uri: String,
    line: u32,
    character: u32,
) -> Result<Option<SignatureHelp>, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character },
        "context": { "triggerKind": 1 }
    });

    let result = lsp_send_request(server_id, "textDocument/signatureHelp".into(), params).await?;

    if result.is_null() {
        return Ok(None);
    }

    let signatures = result
        .get("signatures")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|s| super::types::SignatureInfo {
                    label: s
                        .get("label")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    documentation: s.get("documentation").map(|v| match v {
                        Value::String(s) => s.clone(),
                        _ => v.to_string(),
                    }),
                    parameters: s
                        .get("parameters")
                        .and_then(|v| v.as_array())
                        .map(|params| {
                            params
                                .iter()
                                .map(|p| super::types::ParameterInfo {
                                    label: p
                                        .get("label")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    documentation: p.get("documentation").map(|v| v.to_string()),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(Some(SignatureHelp {
        active_signature: result
            .get("activeSignature")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32),
        active_parameter: result
            .get("activeParameter")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32),
        signatures,
    }))
}

#[tauri::command]
pub async fn lsp_format(
    server_id: String,
    uri: String,
    options: Option<Value>,
) -> Result<Vec<TextEdit>, String> {
    let default_options = serde_json::json!({
        "tabSize": 4,
        "insertSpaces": true
    });
    let opts = options.unwrap_or(default_options);

    let params = serde_json::json!({
        "textDocument": { "uri": uri },
        "options": opts
    });

    let result = lsp_send_request(server_id, "textDocument/formatting".into(), params).await?;

    let edits = result
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|e| {
                    let range = e.get("range").unwrap_or(&Value::Null);
                    TextEdit {
                        range: super::types::Range {
                            start: super::types::Position {
                                line: range
                                    .get("start")
                                    .and_then(|v| v.get("line"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                                character: range
                                    .get("start")
                                    .and_then(|v| v.get("character"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                            },
                            end: super::types::Position {
                                line: range
                                    .get("end")
                                    .and_then(|v| v.get("line"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                                character: range
                                    .get("end")
                                    .and_then(|v| v.get("character"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                            },
                        },
                        new_text: e
                            .get("newText")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(edits)
}

/// `textDocument/rangeFormatting` — the missing half of Monaco's Format
/// Selection action. Without this command the editor advertised no range
/// formatter, so `Ctrl+K Ctrl+F` was a silently dead key.
#[tauri::command]
pub async fn lsp_format_range(
    server_id: String,
    uri: String,
    range: Value,
    options: Option<Value>,
) -> Result<Vec<TextEdit>, String> {
    let default_options = serde_json::json!({ "tabSize": 4, "insertSpaces": true });
    let params = serde_json::json!({
        "textDocument": { "uri": uri },
        "range": range,
        "options": options.unwrap_or(default_options)
    });
    let result = lsp_send_request(server_id, "textDocument/rangeFormatting".into(), params).await?;
    let edits = result
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|e| {
                    let range = e.get("range").unwrap_or(&Value::Null);
                    let pos = |side: &str| super::types::Position {
                        line: range
                            .get(side)
                            .and_then(|v| v.get("line"))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32,
                        character: range
                            .get(side)
                            .and_then(|v| v.get("character"))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as u32,
                    };
                    TextEdit {
                        range: super::types::Range {
                            start: pos("start"),
                            end: pos("end"),
                        },
                        new_text: e
                            .get("newText")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(edits)
}

#[tauri::command]
pub async fn lsp_rename(
    server_id: String,
    uri: String,
    line: u32,
    character: u32,
    new_name: String,
) -> Result<Option<WorkspaceEdit>, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character },
        "newName": new_name
    });

    let result = lsp_send_request(server_id, "textDocument/rename".into(), params).await?;

    if result.is_null() {
        return Ok(None);
    }

    Ok(Some(parse_workspace_edit(&result)))
}

#[tauri::command]
pub async fn lsp_document_symbols(server_id: String, uri: String) -> Result<Vec<Value>, String> {
    let params = serde_json::json!({
        "textDocument": { "uri": uri }
    });

    let result = lsp_send_request(server_id, "textDocument/documentSymbol".into(), params).await?;

    match result {
        Value::Array(items) => Ok(items),
        _ => Ok(Vec::new()),
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn text_edits_of(arr: &Value) -> Vec<TextEdit> {
    arr.as_array()
        .map(|items| {
            items
                .iter()
                .map(|e| {
                    let range = e.get("range").unwrap_or(&Value::Null);
                    TextEdit {
                        range: super::types::Range {
                            start: super::types::Position {
                                line: range
                                    .get("start")
                                    .and_then(|v| v.get("line"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                                character: range
                                    .get("start")
                                    .and_then(|v| v.get("character"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                            },
                            end: super::types::Position {
                                line: range
                                    .get("end")
                                    .and_then(|v| v.get("line"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                                character: range
                                    .get("end")
                                    .and_then(|v| v.get("character"))
                                    .and_then(|v| v.as_u64())
                                    .unwrap_or(0) as u32,
                            },
                        },
                        new_text: e
                            .get("newText")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Flatten a `WorkspaceEdit` into per-URI text edits.
///
/// Both encodings the spec allows have to be read. `changes` is the map form and
/// `documentChanges` is the ordered array form — and which one a server sends is
/// a server-side choice, not a negotiation. rust-analyzer answers `rename` with
/// `documentChanges`, so reading only `changes` produced `{changes: {}}` for
/// exactly the server people rename symbols in most: rename appeared to do
/// nothing, with no error anywhere. Servers are allowed to send both, so both
/// are read and concatenated.
fn parse_workspace_edit(value: &Value) -> WorkspaceEdit {
    let mut changes: HashMap<String, Vec<TextEdit>> = HashMap::new();

    if let Some(obj) = value.get("changes").and_then(|v| v.as_object()) {
        for (uri, edits) in obj {
            changes
                .entry(uri.clone())
                .or_default()
                .extend(text_edits_of(edits));
        }
    }

    if let Some(entries) = value.get("documentChanges").and_then(|v| v.as_array()) {
        for entry in entries {
            // A `documentChanges` entry is either a TextDocumentEdit or a whole
            // file create/rename/delete, which has `kind` instead of `edits`.
            let Some(uri) = entry
                .get("textDocument")
                .and_then(|td| td.get("uri"))
                .and_then(|u| u.as_str())
            else {
                continue;
            };
            if let Some(edits) = entry.get("edits") {
                changes
                    .entry(uri.to_string())
                    .or_default()
                    .extend(text_edits_of(edits));
            }
        }
    }

    WorkspaceEdit { changes }
}
