pub mod tauri_adapter;
pub mod types;

use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use lsp_types;

/// Re-export core LSP types for convenience.
pub use lsp_types::{
    CodeActionOrCommand, Command, CompletionItem, Diagnostic, DiagnosticSeverity, DocumentSymbol,
    Hover, Location, Position, Range, SignatureHelp, SymbolKind, TextEdit, WorkspaceEdit,
};

/// JSON-RPC message parsed from the wire.
#[derive(Debug, Clone)]
pub struct JsonRpcMessage {
    pub jsonrpc: String,
    pub id: Option<Value>,
    pub method: Option<String>,
    pub params: Option<Value>,
    pub result: Option<Value>,
    pub error: Option<Value>,
}

/// Parse a single JSON-RPC message from a buffered reader using
/// Content-Length header framing (the LSP standard transport).
pub fn parse_message(reader: &mut BufReader<impl Read>) -> Option<Value> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let trimmed = line.trim();
        if trimmed.starts_with("Content-Length:") {
            if let Ok(n) = trimmed
                .trim_start_matches("Content-Length:")
                .trim()
                .parse::<usize>()
            {
                content_length = Some(n);
            }
        } else if trimmed.starts_with("Content-Type:") {
            // ignore content-type
        } else if trimmed.is_empty() {
            if let Some(len) = content_length.take() {
                let mut buf = vec![0u8; len];
                reader.read_exact(&mut buf).ok()?;
                return serde_json::from_slice(&buf).ok();
            }
        }
    }
}

/// Encode and write a JSON-RPC message using Content-Length framing.
pub fn write_message(writer: &mut impl Write, msg: &Value) -> Result<(), String> {
    let raw = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    let header = format!("Content-Length: {}\r\n\r\n", raw.len());
    writer
        .write_all(header.as_bytes())
        .map_err(|e| e.to_string())?;
    writer
        .write_all(raw.as_bytes())
        .map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())?;
    Ok(())
}

/// Send a JSON-RPC request and wait for a matching response.
/// The response is matched by request ID via the pending map.
pub fn send_request(
    stdin: &mut impl Write,
    pending: &Arc<Mutex<HashMap<String, Sender<Value>>>>,
    method: &str,
    params: Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    let request_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = channel();
    {
        let mut p = pending.lock().map_err(|e| e.to_string())?;
        p.insert(request_id.clone(), tx);
    }

    let msg = serde_json::json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "method": method,
        "params": params
    });
    write_message(stdin, &msg)?;

    match rx.recv_timeout(Duration::from_secs(timeout_secs)) {
        Ok(resp) => {
            if let Some(error) = resp.get("error") {
                Err(serde_json::to_string(error).unwrap_or_else(|_| "LSP error".into()))
            } else {
                Ok(resp.get("result").cloned().unwrap_or(Value::Null))
            }
        }
        Err(_) => Err(format!(
            "LSP request '{}' timed out after {}s",
            method, timeout_secs
        )),
    }
}

/// Send a JSON-RPC notification (no response expected).
pub fn send_notification(
    stdin: &mut impl Write,
    method: &str,
    params: Value,
) -> Result<(), String> {
    write_message(
        stdin,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        }),
    )
}

/// Build the standard LSP `initialize` params with common client capabilities.
pub fn initialize_params(root_uri: Option<&str>, initialization_options: Option<Value>) -> Value {
    serde_json::json!({
        "processId": null,
        "clientInfo": { "name": "haru", "version": env!("CARGO_PKG_VERSION") },
        "rootUri": root_uri,
        "capabilities": {
            "textDocument": {
                "synchronization": {
                    "didOpen": true,
                    "didChange": true,
                    "didClose": true,
                    "willSave": false,
                    "willSaveWaitUntil": false
                },
                "completion": {
                    "completionItem": {
                        "snippetSupport": true,
                        "documentationFormat": ["markdown", "plaintext"],
                        "commitCharactersSupport": true
                    },
                    "contextSupport": true
                },
                "hover": {
                    "contentFormat": ["markdown", "plaintext"]
                },
                "definition": { "linkSupport": true },
                "references": {},
                "documentSymbol": {
                    "symbolKind": {
                        "valueSet": [
                            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
                            16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26
                        ]
                    },
                    "hierarchicalDocumentSymbolSupport": true
                },
                "codeAction": {
                    "codeActionLiteralSupport": {
                        "codeActionKind": {
                            "valueSet": [
                                "",
                                "quickfix",
                                "refactor",
                                "refactor.extract",
                                "refactor.inline",
                                "refactor.rewrite",
                                "source",
                                "source.organizeImports"
                            ]
                        }
                    },
                    "isPreferredSupport": true,
                    "dataSupport": true
                },
                "diagnostics": {},
                "formatting": {},
                "rename": { "prepareSupport": true },
                "signatureHelp": {
                    "signatureInformation": {
                        "parameterInformation": {
                            "labelOffsetSupport": true
                        },
                        "activeParameterSupport": true
                    },
                    "contextSupport": true
                }
            },
            "workspace": {
                "didChangeConfiguration": {},
                "symbol": {},
                "executeCommand": {}
            },
            "window": {
                "workDoneProgress": true
            }
        },
        "initializationOptions": initialization_options
    })
}

/// Build a text document identifier params block used by many LSP methods.
pub fn text_document_position_params(uri: &str, line: u32, character: u32) -> Value {
    serde_json::json!({
        "textDocument": { "uri": uri },
        "position": { "line": line, "character": character }
    })
}

/// Build a text document identifier.
pub fn text_document_identifier(uri: &str) -> Value {
    serde_json::json!({ "uri": uri })
}
