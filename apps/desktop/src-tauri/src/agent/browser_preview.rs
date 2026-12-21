//! Browser DevTools for the local preview.
//!
//! The Browser tab embeds the dev server in a sandboxed cross-origin iframe:
//! that is the safe default, but it also means the page has no DevTools. This
//! module opens the same loopback URL in a dedicated Tauri webview with the
//! WebView inspector enabled. It is an inspection surface, not a second app
//! window: it has no capability entry, so the page cannot invoke HARU
//! commands, and the URL is re-validated as loopback on the Rust side.

use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use super::preview::{beside_agent, parse_loopback, PREVIEW_BROWSER_ARGS};

const PREVIEW_LABEL: &str = "browser-preview";

#[derive(Debug, Clone, Serialize)]
pub struct BrowserPreviewStatus {
    pub open: bool,
    pub url: Option<String>,
}

fn preview_status(app: &AppHandle, url: Option<String>) -> BrowserPreviewStatus {
    let window = app.get_webview_window(PREVIEW_LABEL);
    let open = window.is_some();
    let url = url.or_else(|| window.and_then(|w| w.url().ok()).map(|u| u.to_string()));
    BrowserPreviewStatus { open, url }
}

/// Open (or reuse) the DevTools-enabled preview for a loopback URL.
///
/// Reusing the label keeps one inspector window per session: navigating it
/// follows the address bar, and calling `open_devtools` again brings the
/// inspector back if the user closed it.
#[tauri::command]
pub async fn browser_preview_open(
    app_handle: AppHandle,
    url: String,
) -> Result<BrowserPreviewStatus, String> {
    let parsed = parse_loopback(&url)?;
    if let Some(existing) = app_handle.get_webview_window(PREVIEW_LABEL) {
        existing
            .navigate(parsed.clone())
            .map_err(|e| format!("Could not navigate the DevTools preview: {e}"))?;
        existing.open_devtools();
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(preview_status(&app_handle, Some(parsed.to_string())));
    }

    let mut builder = WebviewWindowBuilder::new(
        &app_handle,
        PREVIEW_LABEL,
        WebviewUrl::External(parsed.clone()),
    )
    .title("HARU Preview — DevTools")
    .inner_size(960.0, 820.0)
    .min_inner_size(520.0, 400.0)
    .additional_browser_args(PREVIEW_BROWSER_ARGS)
    .devtools(true)
    .focused(true);
    if let Some((x, y, height)) = beside_agent(&app_handle) {
        builder = builder.position(x, y).inner_size(960.0, height.max(480.0));
    }
    let window = builder
        .build()
        .map_err(|e| format!("Could not open the DevTools preview: {e}"))?;
    // Opening immediately is what makes this a DevTools feature rather than a
    // plain detached preview; the window also remains inspectable if closed.
    window.open_devtools();
    Ok(preview_status(&app_handle, Some(parsed.to_string())))
}

#[tauri::command]
pub fn browser_preview_close(app_handle: AppHandle) -> Result<(), String> {
    if let Some(window) = app_handle.get_webview_window(PREVIEW_LABEL) {
        window
            .close()
            .map_err(|e| format!("Could not close the DevTools preview: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub fn browser_preview_status(app_handle: AppHandle) -> Result<BrowserPreviewStatus, String> {
    Ok(preview_status(&app_handle, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_devtools_window_stays_outside_the_capability_set() {
        // The preview loads arbitrary user dev-server code. If a capability
        // ever matched this label, that code could invoke application commands.
        for capability in [
            include_str!("../../capabilities/default.json"),
            include_str!("../../capabilities/agent.json"),
        ] {
            assert!(
                !capability.contains(PREVIEW_LABEL),
                "a Tauri capability must never target the DevTools preview"
            );
        }
        assert_ne!(PREVIEW_LABEL, "design-preview");
    }
}
