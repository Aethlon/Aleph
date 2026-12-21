//! Design mode: a real browser preview with a click-to-inspect picker.
//!
//! The preview is a dedicated Tauri webview window pointed at the user's local
//! dev server. That keeps the app's CSP intact and lets the page run normally
//! (unlike a sandboxed iframe, which cannot execute a Vite/Next dev client).
//! An initialization script installs a picker in the page; the agent window
//! polls the latest selection and shows the selector, computed styles and
//! markup with copy actions.
//!
//! Preview URLs are restricted to loopback hosts. The preview window has no
//! capability entry, so even if it obtained an IPC handle it could not invoke
//! application commands.

use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use super::preview::{beside_agent, parse_loopback, PREVIEW_BROWSER_ARGS};

const PREVIEW_LABEL: &str = "design-preview";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesignPick {
    pub seq: u64,
    pub selector: String,
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub css: String,
    pub markup: String,
    pub markup_truncated: bool,
    pub text: String,
    pub text_truncated: bool,
    pub styles: serde_json::Value,
    pub rect: serde_json::Value,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesignPreviewStatus {
    pub open: bool,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesignPoll {
    pub open: bool,
    pub pick: Option<DesignPick>,
}

fn preview_status(app: &AppHandle, url: Option<String>) -> DesignPreviewStatus {
    let window = app.get_webview_window(PREVIEW_LABEL);
    let open = window.is_some();
    let url = url.or_else(|| window.and_then(|w| w.url().ok()).map(|u| u.to_string()));
    DesignPreviewStatus { open, url }
}

#[tauri::command]
pub async fn design_preview_open(
    app_handle: AppHandle,
    url: String,
) -> Result<DesignPreviewStatus, String> {
    let parsed = parse_loopback(&url)?;
    if let Some(existing) = app_handle.get_webview_window(PREVIEW_LABEL) {
        existing
            .navigate(parsed.clone())
            .map_err(|e| format!("Could not navigate the design preview: {e}"))?;
        let _ = existing.set_focus();
        return Ok(preview_status(&app_handle, Some(parsed.to_string())));
    }

    let mut builder = WebviewWindowBuilder::new(
        &app_handle,
        PREVIEW_LABEL,
        WebviewUrl::External(parsed.clone()),
    )
    .title("HARU Design Preview")
    .inner_size(780.0, 760.0)
    .min_inner_size(420.0, 320.0)
    .additional_browser_args(PREVIEW_BROWSER_ARGS)
    .initialization_script(PICKER_SCRIPT)
    .focused(true);
    if let Some((x, y, height)) = beside_agent(&app_handle) {
        builder = builder.position(x, y).inner_size(780.0, height.max(420.0));
    }
    builder
        .build()
        .map_err(|e| format!("Could not open the design preview: {e}"))?;
    Ok(preview_status(&app_handle, Some(parsed.to_string())))
}

#[tauri::command]
pub fn design_preview_close(app_handle: AppHandle) -> Result<(), String> {
    if let Some(window) = app_handle.get_webview_window(PREVIEW_LABEL) {
        window
            .close()
            .map_err(|e| format!("Could not close the design preview: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub fn design_preview_status(app_handle: AppHandle) -> Result<DesignPreviewStatus, String> {
    Ok(preview_status(&app_handle, None))
}

#[tauri::command]
pub fn design_preview_set_picker(app_handle: AppHandle, enabled: bool) -> Result<(), String> {
    let Some(window) = app_handle.get_webview_window(PREVIEW_LABEL) else {
        return Err("The design preview is not open".to_string());
    };
    window
        .eval(format!(
            "window.__HARU_DESIGN_SET_ENABLED__ && window.__HARU_DESIGN_SET_ENABLED__({enabled});"
        ))
        .map_err(|e| format!("Could not update the picker: {e}"))
}

fn parse_eval_result(raw: &str) -> Option<DesignPick> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    if value.is_null() {
        return None;
    }
    if let Some(inner) = value.as_str() {
        return serde_json::from_str(inner).ok();
    }
    serde_json::from_value(value).ok()
}

#[tauri::command]
pub async fn design_preview_poll(app_handle: AppHandle) -> Result<DesignPoll, String> {
    let Some(window) = app_handle.get_webview_window(PREVIEW_LABEL) else {
        return Ok(DesignPoll {
            open: false,
            pick: None,
        });
    };
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = std::sync::Arc::new(parking_lot::Mutex::new(Some(tx)));
    let tx_for_callback = tx.clone();
    window
        .eval_with_callback("window.__HARU_DESIGN_PICK__ || null", move |raw| {
            if let Some(sender) = tx_for_callback.lock().take() {
                let _ = sender.send(raw);
            }
        })
        .map_err(|e| format!("Could not read the preview selection: {e}"))?;
    let raw = tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .map_err(|_| "The design preview did not answer in time".to_string())?
        .map_err(|_| "The design preview closed".to_string())?;
    Ok(DesignPoll {
        open: true,
        pick: parse_eval_result(&raw),
    })
}

/// Injected into every document in the preview window. It owns the hover
/// outline and the last-picked payload; Rust only reads `__HARU_DESIGN_PICK__`.
const PICKER_SCRIPT: &str = include_str!("../../../src/agent-window/review/designPicker.js");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_script_keeps_the_contract_tokens() {
        assert!(PICKER_SCRIPT.contains("__HARU_DESIGN_PICK__"));
        assert!(PICKER_SCRIPT.contains("__HARU_DESIGN_SET_ENABLED__"));
        assert!(PICKER_SCRIPT.contains("getComputedStyle"));
        assert!(PICKER_SCRIPT.contains("outerHTML"));
        assert!(PICKER_SCRIPT.contains("selectorFor"));
    }

    #[test]
    fn eval_result_parses_objects_and_quoted_strings() {
        let pick = serde_json::json!({
            "seq": 1, "selector": "#app", "tag": "div", "id": "app",
            "classes": [], "css": "#app {}", "markup": "<div id=\"app\"></div>",
            "markup_truncated": false, "text": "", "text_truncated": false,
            "styles": {}, "rect": {}, "url": "http://localhost:3000", "title": "App"
        });
        assert!(parse_eval_result(&pick.to_string()).is_some());
        assert!(parse_eval_result(&serde_json::to_string(&pick.to_string()).unwrap()).is_some());
        assert!(parse_eval_result("null").is_none());
    }
}
