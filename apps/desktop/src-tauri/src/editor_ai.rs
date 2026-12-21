// One-off AI requests for the editor surface.
//
// This is deliberately separate from the harness: inline explain/refactor/
// test/doc actions are short, user-triggered turns that must not appear in the
// chat transcript or mutate files behind the user's back. The frontend shows
// the result in an overlay and applies it only on an explicit action.
use serde::{Deserialize, Serialize};

use crate::llm::{Client, LlmRequest};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditorAiKind {
    Explain,
    Refactor,
    Tests,
    Docs,
    Completion,
    Inline,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorAiResult {
    pub text: String,
    pub model: String,
}

fn code_only(kind: EditorAiKind) -> bool {
    matches!(
        kind,
        EditorAiKind::Refactor | EditorAiKind::Inline | EditorAiKind::Completion
    )
}

fn system_prompt(kind: EditorAiKind) -> &'static str {
    match kind {
        EditorAiKind::Explain => {
            "You are Aleph's code explainer. Explain the selected code to a working developer: \
             what it does, the important control flow, and any non-obvious risks. Be concise, use \
             short paragraphs or a short list. Do not rewrite the code unless asked."
        }
        EditorAiKind::Refactor => {
            "You are Aleph's refactoring editor. Return only the replacement code for the selected \
             range. Preserve behavior unless the request explicitly asks for a behavior change. No \
             markdown fences, no prose, no explanation."
        }
        EditorAiKind::Tests => {
            "You are Aleph's test generator. Produce a complete, runnable test file for the selected \
             code, using the project's existing test framework and style. Return only the test file \
             contents. No markdown fences, no prose."
        }
        EditorAiKind::Docs => {
            "You are Aleph's documentation generator. Return the selected code with accurate \
             documentation comments added, or a focused documentation block when the request is \
             about a module/API. Preserve the original code. No markdown fences, no prose."
        }
        EditorAiKind::Completion => {
            "You are Aleph's inline completion engine. Continue the code at the cursor. Return only \
             the text to insert at the cursor, not the existing prefix or suffix. No markdown \
             fences, no prose. Keep it short."
        }
        EditorAiKind::Inline => {
            "You are Aleph's inline editor. Apply the user's requested change to the selected code. \
             Return only the replacement code. No markdown fences, no prose."
        }
    }
}

fn strip_fences(text: &str) -> String {
    let trimmed = text.trim();
    if !trimmed.starts_with("```") {
        return trimmed.to_string();
    }
    let mut lines = trimmed.lines();
    let _ = lines.next();
    let mut body: Vec<&str> = lines.collect();
    if body
        .last()
        .is_some_and(|line| line.trim_start().starts_with("```"))
    {
        body.pop();
    }
    body.join("\n").trim_end().to_string()
}

#[tauri::command]
pub async fn ai_edit_run(
    kind: EditorAiKind,
    prompt: String,
    code: String,
    language: String,
    path: String,
    provider: Option<String>,
    model: Option<String>,
) -> Result<EditorAiResult, String> {
    let code = code.chars().take(24_000).collect::<String>();
    if !crate::projects::is_path_trusted(&path) {
        return Err(
            "This workspace is not trusted. Trust it before sending code to the AI provider."
                .to_string(),
        );
    }
    let user = format!(
        "File: {path}\nLanguage: {language}\n\nRequest: {prompt}\n\nSelected code:\n{code}"
    );
    let turn =
        crate::provider_store::resolve_turn(provider.as_deref(), None, None, model.as_deref());
    let client = Client::new().map_err(|e| e.to_string())?;
    let req = LlmRequest::new(&turn.model, user)
        .with_system(system_prompt(kind))
        .with_max_output_tokens(if code_only(kind) { 2048 } else { 1200 })
        .with_temperature(if code_only(kind) { 0.15 } else { 0.3 });
    let response = client
        .generate(&req, &turn.url, turn.api_key.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    let text = if code_only(kind) {
        strip_fences(&response.text)
    } else {
        response.text.trim().to_string()
    };
    if text.is_empty() {
        return Err("The provider returned an empty response.".to_string());
    }
    Ok(EditorAiResult {
        text,
        model: turn.model,
    })
}
