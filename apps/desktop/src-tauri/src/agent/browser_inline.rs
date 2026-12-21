//! An inline-looking, real Chromium surface for the Browser tab.
//!
//! An iframe cannot load pages that send `X-Frame-Options` or a restrictive
//! `frame-ancestors` (most of the web). A child webview inside the agent window
//! loads them, but the window is rendered with WebView2 controllers whose
//! z-order is owned by the main webview, so the child is painted underneath the
//! app's UI and never becomes visible.
//!
//! The surface is therefore a borderless, owned `WebviewWindow` positioned
//! exactly over the React stage. It looks like part of the Browser tab (the
//! toolbar stays in the app), loads any http(s) page, and has no capability
//! entry, so page JavaScript cannot invoke HARU commands. The frontend keeps it
//! in place while the dock resizes or the app window moves.

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

use super::browser_agent::{self, active_window, CAPTURE_JS};
use super::design_mode::DesignPick;
use super::preview::PREVIEW_BROWSER_ARGS;

const PARENT_LABEL: &str = "agent";
const PICKER_SCRIPT: &str = include_str!("../../../src/agent-window/review/designPicker.js");
static PICKER_ACTIVE: AtomicBool = AtomicBool::new(false);

fn inline_init_script() -> String {
    // Install the picker dormant so normal clicking/typing works until the user arms Pick mode.
    format!(
        "{PICKER_SCRIPT}\nwindow.__HARU_DESIGN_SET_ENABLED__ && window.__HARU_DESIGN_SET_ENABLED__(false);"
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct InlinePoll {
    pub open: bool,
    pub pick: Option<DesignPick>,
}

fn parse_web_url(raw: &str) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("A URL is required".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("Invalid URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("The browser only loads http:// and https:// URLs".to_string());
    }
    Ok(parsed)
}

fn agent_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    app.get_webview_window(PARENT_LABEL)
        .or_else(|| app.get_webview_window("main"))
        .ok_or_else(|| "The agent window is not available".to_string())
}

/// Convert a CSS viewport rectangle into a physical screen rectangle.
fn screen_rect(
    parent: &WebviewWindow,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(PhysicalPosition<i32>, PhysicalSize<u32>), String> {
    let scale = parent.scale_factor().unwrap_or(1.0);
    let origin = parent
        .inner_position()
        .map_err(|e| format!("Could not read the agent window position: {e}"))?;
    let left = origin.x as f64 + x * scale;
    let top = origin.y as f64 + y * scale;
    Ok((
        PhysicalPosition::new(left.round() as i32, top.round() as i32),
        PhysicalSize::new(
            (width * scale).round().max(1.0) as u32,
            (height * scale).round().max(1.0) as u32,
        ),
    ))
}

fn apply_bounds(
    parent: &WebviewWindow,
    overlay: &WebviewWindow,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let (position, size) = screen_rect(parent, x, y, width, height)?;
    overlay
        .set_position(position)
        .map_err(|e| format!("Could not position the browser: {e}"))?;
    overlay
        .set_size(size)
        .map_err(|e| format!("Could not size the browser: {e}"))?;
    Ok(())
}

pub(super) fn create_overlay(
    app: &AppHandle,
    label: &str,
    url: url::Url,
) -> Result<WebviewWindow, String> {
    let parent = agent_window(app)?;
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url))
        .title("HARU Browser")
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .skip_taskbar(true)
        .shadow(false)
        .always_on_top(false)
        .focused(false)
        .visible(false)
        // The same WebView2 environment options as every other window: adding
        // a second environment on the shared user-data folder with different
        // options fails with ERROR_INVALID_STATE and leaves a dead webview.
        .additional_browser_args(PREVIEW_BROWSER_ARGS)
        .initialization_script(CAPTURE_JS)
        .initialization_script(&inline_init_script())
        .on_navigation(|url| matches!(url.scheme(), "http" | "https" | "about"))
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .inner_size(800.0, 600.0);
    let builder = builder
        .parent(&parent)
        .map_err(|e| format!("Could not attach the browser to the agent window: {e}"))?;
    let overlay = builder
        .build()
        .map_err(|e| format!("Could not create the browser surface: {e}"))?;
    Ok(overlay)
}

#[tauri::command]
pub async fn browser_inline_open(
    app: AppHandle,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    attach_only: Option<bool>,
) -> Result<(), String> {
    let _transition = browser_agent::BROWSER_TRANSITION.lock().await;
    let parent = agent_window(&app)?;
    let overlay = if attach_only.unwrap_or(false) {
        active_window(&app).ok_or("The shared browser tab has closed")?
    } else {
        browser_agent::open_dock_page(&app, parse_web_url(&url)?)?
    };
    apply_bounds(&parent, &overlay, x, y, width, height)?;
    overlay
        .show()
        .map_err(|e| format!("Could not show the browser: {e}"))?;
    Ok(())
}

#[tauri::command]
pub fn browser_inline_bounds(
    app: AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<bool, String> {
    let Some(overlay) = active_window(&app) else {
        return Ok(false);
    };
    let parent = agent_window(&app)?;
    apply_bounds(&parent, &overlay, x, y, width, height)?;
    Ok(true)
}

#[tauri::command]
pub fn browser_inline_navigate(app: AppHandle, url: String) -> Result<(), String> {
    let parsed = parse_web_url(&url)?;
    let Some(overlay) = active_window(&app) else {
        return Ok(());
    };
    overlay.navigate(parsed).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn browser_inline_reload(app: AppHandle) -> Result<(), String> {
    let Some(overlay) = active_window(&app) else {
        return Err("The browser surface closed before it could reload".into());
    };
    overlay
        .eval("window.location.reload()")
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn browser_inline_close(app: AppHandle) -> Result<(), String> {
    PICKER_ACTIVE.store(false, Ordering::Relaxed);
    browser_agent::close(&app).await
}

#[tauri::command]
pub fn browser_inline_status(app: AppHandle) -> Result<Option<String>, String> {
    Ok(active_window(&app)
        .and_then(|overlay| overlay.url().ok())
        .map(|url| url.to_string()))
}

#[tauri::command]
pub fn browser_inline_set_picker(app: AppHandle, enabled: bool) -> Result<(), String> {
    PICKER_ACTIVE.store(enabled, Ordering::Relaxed);
    let Some(overlay) = active_window(&app) else {
        return Err("The inline browser is not open".to_string());
    };
    let install_if_missing = if enabled {
        format!(
            "if (!window.__HARU_DESIGN_INSTALLED__) {{ {PICKER_SCRIPT} }}\n\
             window.__HARU_DESIGN_PICK__ = null;\n\
             window.__HARU_DESIGN_SET_ENABLED__ && window.__HARU_DESIGN_SET_ENABLED__(true);"
        )
    } else {
        "window.__HARU_DESIGN_SET_ENABLED__ && window.__HARU_DESIGN_SET_ENABLED__(false);"
            .to_string()
    };
    overlay
        .eval(&install_if_missing)
        .map_err(|e| format!("Could not update browser picker: {e}"))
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
pub async fn browser_inline_poll(app: AppHandle) -> Result<InlinePoll, String> {
    let Some(overlay) = active_window(&app) else {
        return Ok(InlinePoll {
            open: false,
            pick: None,
        });
    };
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = std::sync::Arc::new(parking_lot::Mutex::new(Some(tx)));
    let tx_for_callback = tx.clone();
    overlay
        .eval_with_callback(
            "(function(){ var p = window.__HARU_DESIGN_PICK__ || null; if (p) { window.__HARU_DESIGN_PICK__ = null; window.__HARU_DESIGN_SET_ENABLED__ && window.__HARU_DESIGN_SET_ENABLED__(false); } return p; })()",
            move |raw| {
                if let Some(sender) = tx_for_callback.lock().take() {
                    let _ = sender.send(raw);
                }
            },
        )
        .map_err(|e| format!("Could not read inline browser selection: {e}"))?;
    let raw = tokio::time::timeout(Duration::from_secs(2), rx)
        .await
        .map_err(|_| "The inline browser did not answer in time".to_string())?
        .map_err(|_| "The inline browser closed".to_string())?;
    let pick = parse_eval_result(&raw);
    if pick.is_some() {
        PICKER_ACTIVE.store(false, Ordering::Relaxed);
        if let Ok(parent) = agent_window(&app) {
            let _ = parent.set_focus();
        }
    }
    Ok(InlinePoll { open: true, pick })
}

#[tauri::command]
pub fn browser_inline_set_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    let Some(overlay) = active_window(&app) else {
        return Ok(());
    };
    if visible {
        overlay.show().map_err(|e| e.to_string())?;
    } else {
        overlay.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub async fn browser_inline_screenshot(app: AppHandle) -> Result<String, String> {
    let overlay =
        active_window(&app).ok_or_else(|| "The inline browser is not open".to_string())?;
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Could not resolve the app data directory: {e}"))?
        .join("browser-screenshots");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let path = dir.join(format!(
        "inline-{}.png",
        chrono::Utc::now().timestamp_millis()
    ));
    super::browser_agent::capture_window_png(&overlay, &path).await?;
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn browser_inline_snapshot_html(app: AppHandle) -> Result<String, String> {
    let overlay =
        active_window(&app).ok_or_else(|| "The inline browser is not open".to_string())?;
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = std::sync::Arc::new(parking_lot::Mutex::new(Some(tx)));
    let tx_for_callback = tx.clone();
    overlay
        .eval_with_callback(
            "(function(){ var h = document.documentElement ? document.documentElement.outerHTML : ''; return h.length > 2000000 ? h.slice(0, 2000000) : h; })()",
            move |raw| {
                if let Some(sender) = tx_for_callback.lock().take() {
                    let _ = sender.send(raw);
                }
            },
        )
        .map_err(|e| format!("Could not capture page HTML: {e}"))?;
    let raw = tokio::time::timeout(Duration::from_secs(3), rx)
        .await
        .map_err(|_| "Timed out capturing page HTML".to_string())?
        .map_err(|_| "The inline browser closed".to_string())?;
    let html = serde_json::from_str::<String>(&raw).unwrap_or(raw);
    Ok(html)
}

#[cfg(test)]
mod tests {
    use super::{inline_init_script, parse_web_url};

    #[test]
    fn only_http_and_https_are_accepted() {
        assert!(parse_web_url("https://example.com").is_ok());
        assert!(parse_web_url("http://localhost:3000").is_ok());
        assert!(parse_web_url("javascript:alert(1)").is_err());
        assert!(parse_web_url("file:///C:/secret").is_err());
        assert!(parse_web_url("").is_err());
    }

    #[test]
    fn init_script_installs_picker_dormant() {
        let script = inline_init_script();
        assert!(script.contains("__HARU_DESIGN_SET_ENABLED__"));
        assert!(script.contains("__HARU_DESIGN_SET_ENABLED__(false)"));
    }
}
