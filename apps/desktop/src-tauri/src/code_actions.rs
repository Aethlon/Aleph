//! `textDocument/codeAction` over a real (multi-line) range, and the apply step
//! that follows it - the one gap in the existing plumbing.
//!
//! `zed_lsp::tauri_adapter::lsp_code_actions` builds a **zero-width** range from
//! a line/character pair, which is right for a lightbulb at a cursor and wrong
//! for the range-shaped refactorings: rust-analyzer only offers
//! `refactor.extract.function` when the request range covers the expression to
//! lift out, and with `start == end` it offers nothing at all. There is also no
//! public way to run a *range* request through the existing adapter - its
//! request helper is module-private - and adding a parameter to a command six
//! other call sites share is exactly the kind of change that breaks the
//! lightbulb everyone already depends on.
//!
//! So this is additive and stateless: the selection and the apply happen inside
//! one call, so no index ever escapes to a caller that could hold it stale, and
//! the adapter's own action cache is left untouched (an extract that runs
//! between two lightbulb openings cannot invalidate the indices the lightbulb is
//! still holding).
//!
//! The match happens here rather than in the frontend for the same reason: the
//! chosen action is the one this request produced, so choosing and applying can
//! never disagree the way a re-fetched list can
//! (`LspClient.applyCodeActionByTitle` documents that failure).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The action the server offered, and what applying it produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceActionHit {
    /// `title` as the server sent it.
    pub title: String,
    /// `kind` as the server sent it; empty for a bare `Command` action, which
    /// the spec allows to carry no kind at all.
    pub kind: String,
    /// The `WorkspaceEdit` the action produced, or null when it was a
    /// command-only action whose execution returned no edit.
    pub edit: Option<Value>,
}

/// `action: null` means the server offered nothing matching - the caller says
/// so rather than pretending a refactor happened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceActionResult {
    pub action: Option<SourceActionHit>,
}

/// `kind` match: exact, or a dotted child of a requested prefix (`refactor`
/// matches `refactor.extract.function`). Deliberately dot-aware —
/// `refactor.extract` must not match `refactor.extractAll`.
fn kind_matches(kind: &str, prefixes: &[String]) -> bool {
    let kind = kind.trim();
    if kind.is_empty() {
        return false;
    }
    prefixes.iter().any(|prefix| {
        let prefix = prefix.trim();
        !prefix.is_empty() && (kind == prefix || kind.starts_with(&format!("{}.", prefix)))
    })
}

fn title_matches(title: &str, titles: &[String]) -> bool {
    let title = title.trim().to_lowercase();
    if title.is_empty() {
        return false;
    }
    titles
        .iter()
        .any(|candidate| candidate.trim().to_lowercase() == title)
}

/// Pick the first offered action a caller asked for.
///
/// Kind wins over title: a title is display text (and localized by some
/// servers), while a kind is the stable identity. Server order decides between
/// two candidates of equal standing, so an `isPreferred`-style ordering the
/// server applied still wins. Returns the index into `actions`, or `None` when
/// nothing matched - never a silent fallback to the server's first action.
pub fn select_action(
    actions: &[Value],
    kind_prefixes: &[String],
    titles: &[String],
) -> Option<usize> {
    if let Some(index) = actions.iter().position(|action| {
        action
            .get("kind")
            .and_then(|kind| kind.as_str())
            .map(|kind| kind_matches(kind, kind_prefixes))
            .unwrap_or(false)
    }) {
        return Some(index);
    }
    actions.iter().position(|action| {
        action
            .get("title")
            .and_then(|title| title.as_str())
            .map(|title| title_matches(title, titles))
            .unwrap_or(false)
    })
}

/// Run `textDocument/codeAction` over `start..end` and apply the first offered
/// action that matches a requested kind or title.
///
/// Returns the action's `WorkspaceEdit` for the caller to push into the model as
/// one undoable operation - this command never edits a file.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // the parameter list is the IPC contract
pub async fn lsp_apply_source_action(
    server_id: String,
    uri: String,
    start_line: u32,
    start_character: u32,
    end_line: u32,
    end_character: u32,
    diagnostics: Vec<Value>,
    kind_prefixes: Vec<String>,
    titles: Vec<String>,
) -> Result<SourceActionResult, String> {
    if kind_prefixes.is_empty() && titles.is_empty() {
        return Err("lsp_apply_source_action needs a kind or a title to match".to_string());
    }
    if (end_line, end_character) < (start_line, start_character) {
        return Err("lsp_apply_source_action got an inverted range".to_string());
    }

    let params = serde_json::json!({
        "textDocument": { "uri": uri },
        "range": {
            "start": { "line": start_line, "character": start_character },
            "end": { "line": end_line, "character": end_character }
        },
        "context": {
            "diagnostics": diagnostics,
            // 2 = Invoked. A programmatic run must not look like a keystroke:
            // servers that filter quickfixes by trigger kind rely on this.
            "triggerKind": 2
        }
    });

    let result =
        crate::lsp::lsp_send_request(server_id.clone(), "textDocument/codeAction".into(), params)
            .await?;

    // A server may answer with a bare `Command[]`; those carry no `kind` and are
    // still matchable by title.
    let actions: Vec<Value> = match result {
        Value::Array(items) => items,
        _ => Vec::new(),
    };

    let Some(index) = select_action(&actions, &kind_prefixes, &titles) else {
        return Ok(SourceActionResult { action: None });
    };
    let action = actions
        .get(index)
        .cloned()
        .ok_or_else(|| format!("code action index {} out of range", index))?;

    let title = action
        .get("title")
        .and_then(|title| title.as_str())
        .unwrap_or_default()
        .to_string();
    let kind = action
        .get("kind")
        .and_then(|kind| kind.as_str())
        .unwrap_or_default()
        .to_string();

    // Same precedence as zed_lsp::tauri_adapter::lsp_apply_code_action: an
    // inline edit wins, otherwise the action is a command to execute.
    let mut edit: Option<Value> = None;
    if let Some(inline) = action.get("edit") {
        if inline.is_object() {
            edit = Some(inline.clone());
        }
    }
    if edit.is_none() {
        if let Some(command) = action
            .get("command")
            .and_then(|command| command.as_str())
            .filter(|command| !command.is_empty())
        {
            let arguments = action
                .get("arguments")
                .and_then(|arguments| arguments.as_array())
                .cloned()
                .unwrap_or_default();
            let outcome = crate::lsp::lsp_send_request(
                server_id,
                "workspace/executeCommand".into(),
                serde_json::json!({ "command": command, "arguments": arguments }),
            )
            .await?;
            if outcome.is_object()
                && (outcome.get("changes").is_some() || outcome.get("documentChanges").is_some())
            {
                edit = Some(outcome);
            }
        }
    }

    Ok(SourceActionResult {
        action: Some(SourceActionHit { title, kind, edit }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kinds() -> Vec<String> {
        vec!["refactor.extract".to_string(), "source".to_string()]
    }

    #[test]
    fn a_kind_matches_itself_and_dotted_children() {
        let prefixes = vec!["refactor.extract".to_string()];
        assert!(kind_matches("refactor.extract", &prefixes));
        assert!(kind_matches("refactor.extract.function", &prefixes));
        assert!(!kind_matches("refactor.extractAll", &prefixes));
        assert!(!kind_matches("refactor.inline", &prefixes));
    }

    #[test]
    fn an_empty_kind_never_matches() {
        assert!(!kind_matches("   ", &kinds()));
    }

    #[test]
    fn a_kind_beat_is_taken_over_a_title() {
        let actions = vec![
            json!({ "title": "Extract function", "kind": "refactor.inline" }),
            json!({ "title": "Do the thing", "kind": "refactor.extract.function" }),
        ];
        assert_eq!(
            select_action(&actions, &kinds(), &["extract function".into()]),
            Some(1)
        );
    }

    #[test]
    fn server_order_decides_between_two_matching_actions() {
        let actions = vec![
            json!({ "title": "Extract block", "kind": "refactor.extract.block" }),
            json!({ "title": "Extract function", "kind": "refactor.extract.function" }),
        ];
        assert_eq!(select_action(&actions, &kinds(), &[]), Some(0));
    }

    #[test]
    fn titles_are_the_fallback_for_bare_commands() {
        let actions = vec![
            json!({ "title": "Organize Imports" }),
            json!({ "command": "editor.action.other", "title": "Other" }),
        ];
        assert_eq!(
            select_action(&actions, &[], &["organize imports".into()]),
            Some(0)
        );
    }

    #[test]
    fn nothing_matching_is_none_not_a_fallback_to_the_first_action() {
        let actions = vec![json!({ "title": "Convert to template string" })];
        assert_eq!(
            select_action(&actions, &kinds(), &["extract function".into()]),
            None
        );
        assert_eq!(select_action(&actions, &[], &[]), None);
    }

    #[test]
    fn an_empty_title_needle_never_matches() {
        let actions = vec![json!({ "title": "Anything" })];
        assert_eq!(select_action(&actions, &[], &["  ".into()]), None);
    }
}
