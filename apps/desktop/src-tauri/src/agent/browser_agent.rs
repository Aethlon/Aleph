//! Browser tools for the same capability-less page shown in the agent dock.
//! Rust drives the active tab through the capture script. Page content is
//! untrusted and the page cannot invoke HARU commands.

use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

const LABEL: &str = "browser-inline";
pub(super) static BROWSER_TRANSITION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const EVAL_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_URL_CHARS: usize = 4096;
const MAX_SCRIPT_CHARS: usize = 100_000;
const MAX_RESULT_CHARS: usize = 512_000;
const MAX_ELEMENTS: usize = 250;
/// Bounded so a runaway agent cannot spawn unbounded webviews.
const MAX_TABS: usize = 4;
/// A page dialog policy takes a short string, not a document.
const MAX_DIALOG_PROMPT_CHARS: usize = 2_000;
/// Upload limits: per file, per call, and total bytes staged into the page.
pub const MAX_UPLOAD_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_UPLOAD_FILES: usize = 5;
/// Five 5 MiB files would otherwise move 25 MiB through chunked eval. A page
/// upload is not a bulk transfer; cap the whole call so a mistake fails fast.
pub const MAX_UPLOAD_TOTAL_BYTES: u64 = 10 * 1024 * 1024;
/// Base64 carried by one eval call. `eval_json` rejects a script over 100 KB and
/// a chunk has roughly 600 bytes of wrapper, so 90 KB of base64 fits with room
/// to spare while keeping each IPC message manageable.
const UPLOAD_CHUNK_BASE64: usize = 90_000;
/// Frames are listed, not driven; a page cannot make the agent page huge.
const MAX_FRAMES: usize = 50;

#[derive(Debug, Clone, Serialize)]
pub struct BrowserTabInfo {
    pub id: String,
    pub url: Option<String>,
    pub title: Option<String>,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BrowserAgentStatus {
    pub open: bool,
    pub url: Option<String>,
    pub title: Option<String>,
    pub active: Option<String>,
    pub tabs: Vec<BrowserTabInfo>,
}

#[derive(Default)]
struct TabRegistry {
    ids: Vec<String>,
    active: Option<String>,
}

static TABS: std::sync::OnceLock<parking_lot::Mutex<TabRegistry>> = std::sync::OnceLock::new();

fn tabs() -> &'static parking_lot::Mutex<TabRegistry> {
    TABS.get_or_init(|| parking_lot::Mutex::new(TabRegistry::default()))
}

/// Tab ids are `t1`..`t4`; the first tab keeps the original window label so an
/// existing window (and the capability audit) is unchanged.
fn tab_label(id: &str) -> String {
    if id == "t1" {
        LABEL.to_string()
    } else {
        format!("{LABEL}-{id}")
    }
}

fn is_tab_id(id: &str) -> bool {
    let Some(number) = id.strip_prefix('t') else {
        return false;
    };
    !number.is_empty()
        && number.len() <= 2
        && number.chars().all(|c| c.is_ascii_digit())
        && number
            .parse::<usize>()
            .map(|n| n >= 1 && n <= MAX_TABS)
            .unwrap_or(false)
}

fn next_tab_id(registry: &TabRegistry) -> Option<String> {
    (1..=MAX_TABS)
        .map(|number| format!("t{number}"))
        .find(|id| !registry.ids.contains(id))
}

fn active_tab_id() -> Option<String> {
    let registry = tabs().lock();
    registry
        .active
        .clone()
        .or_else(|| registry.ids.first().cloned())
}

fn ensure_tab_window(app: &AppHandle, tab_id: &str) -> Result<WebviewWindow, String> {
    if !is_tab_id(tab_id) {
        return Err(format!(
            "`{tab_id}` is not a browser tab id (use t1..t{MAX_TABS})"
        ));
    }
    app.get_webview_window(&tab_label(tab_id)).ok_or_else(|| {
        format!("Browser tab {tab_id} is not open. Open it with browser_open or browser_tabs new.")
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserElement {
    #[serde(rename = "ref")]
    pub ref_id: String,
    pub role: String,
    pub name: String,
    pub tag: String,
    #[serde(default)]
    pub input_type: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub checked: Option<bool>,
    #[serde(default)]
    pub disabled: bool,
    pub selector: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserSnapshot {
    pub url: String,
    pub title: String,
    pub text: String,
    pub truncated: bool,
    pub headings: Vec<serde_json::Value>,
    pub links: Vec<serde_json::Value>,
    pub inputs: Vec<serde_json::Value>,
    pub buttons: Vec<serde_json::Value>,
    pub elements: Vec<BrowserElement>,
}

#[derive(Debug, Clone, Default)]
pub struct BrowserTarget {
    pub selector: Option<String>,
    pub ref_id: Option<String>,
}

impl BrowserTarget {
    pub fn new(selector: Option<String>, ref_id: Option<String>) -> Result<Self, String> {
        let selector = selector
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let ref_id = ref_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        match (&selector, &ref_id) {
            (Some(_), Some(_)) => Err("Pass either `ref` or `selector`, not both.".to_string()),
            (None, None) => {
                Err("Pass a `ref` from browser_snapshot or a CSS `selector`.".to_string())
            }
            (Some(selector), None) => {
                if selector.chars().count() > 1024 {
                    return Err("The selector is longer than 1024 characters.".to_string());
                }
                if selector.contains('\0') {
                    return Err("The selector contains a NUL byte.".to_string());
                }
                Ok(Self {
                    selector: Some(selector.clone()),
                    ref_id: None,
                })
            }
            (None, Some(ref_id)) => {
                if !is_ref(&ref_id) {
                    return Err(format!(
                        "`{ref_id}` is not an element ref. Refs look like `e12` and come from browser_snapshot."
                    ));
                }
                Ok(Self {
                    selector: None,
                    ref_id: Some(ref_id.clone()),
                })
            }
        }
    }

    fn js_locator(&self) -> String {
        if let Some(ref_id) = &self.ref_id {
            format!("document.querySelector('[data-haru-ref=\"{}\"]')", ref_id)
        } else {
            let selector = self.selector.as_deref().unwrap_or("body");
            format!("document.querySelector({})", json_string(selector))
        }
    }
}

pub fn is_ref(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some('e'))
        && chars.clone().count() > 0
        && chars.clone().count() <= 6
        && chars.all(|c| c.is_ascii_digit())
}

/// Parse a URL the agent browser may load. Only http(s) is allowed; credentials
/// in the URL are refused so a snapshot or log never carries a secret.
pub fn parse_web_url(input: &str) -> Result<url::Url, String> {
    let input = input.trim();
    if input.len() > MAX_URL_CHARS {
        return Err(format!("URL is longer than {MAX_URL_CHARS} characters"));
    }
    let parsed = url::Url::parse(input).map_err(|e| format!("Invalid browser URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("The agent browser only loads http:// and https:// URLs".to_string());
    }
    if parsed.host().is_none() {
        return Err("Browser URL has no host".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Browser URLs must not contain credentials".to_string());
    }
    Ok(parsed)
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn status_of(app: &AppHandle) -> BrowserAgentStatus {
    let mut registry = tabs().lock();
    // Drop ids whose window was closed outside the tab manager.
    registry
        .ids
        .retain(|id| app.get_webview_window(&tab_label(id)).is_some());
    if registry
        .active
        .as_ref()
        .map(|id| !registry.ids.contains(id))
        .unwrap_or(false)
    {
        registry.active = None;
    }
    let active = registry
        .active
        .clone()
        .or_else(|| registry.ids.first().cloned());
    let tabs = registry
        .ids
        .iter()
        .map(|id| {
            let window = app.get_webview_window(&tab_label(id));
            BrowserTabInfo {
                id: id.clone(),
                url: window
                    .as_ref()
                    .and_then(|w| w.url().ok())
                    .map(|u| u.to_string()),
                title: window
                    .as_ref()
                    .and_then(|w| w.title().ok())
                    .filter(|t| !t.is_empty()),
                active: active.as_deref() == Some(id.as_str()),
            }
        })
        .collect::<Vec<_>>();
    let current = active
        .as_ref()
        .and_then(|id| tabs.iter().find(|tab| &tab.id == id));
    BrowserAgentStatus {
        open: !tabs.is_empty(),
        url: current.and_then(|tab| tab.url.clone()),
        title: current.and_then(|tab| tab.title.clone()),
        active,
        tabs,
    }
}

pub(super) fn active_window(app: &AppHandle) -> Option<WebviewWindow> {
    active_tab_id().and_then(|id| app.get_webview_window(&tab_label(&id)))
}

fn show_in_dock(app: &AppHandle, url: &url::Url) {
    let _ = app.emit_to("agent", "haru:embedded-browser-show", url.as_str());
}

pub(super) fn open_dock_page(app: &AppHandle, parsed: url::Url) -> Result<WebviewWindow, String> {
    let id = active_tab_id().unwrap_or_else(|| "t1".to_string());
    open_page(app, &id, parsed)
}

fn open_page(app: &AppHandle, id: &str, parsed: url::Url) -> Result<WebviewWindow, String> {
    let label = tab_label(id);
    let window = match app.get_webview_window(&label) {
        Some(window) => {
            if window.url().map_or(true, |current| current != parsed) {
                window.navigate(parsed).map_err(|error| error.to_string())?;
            }
            window
        }
        None => super::browser_inline::create_overlay(app, &label, parsed)?,
    };
    activate_tab(app, id)?;
    Ok(window)
}

fn activate_tab(app: &AppHandle, id: &str) -> Result<(), String> {
    if let Some(previous) = active_window(app) {
        if previous.label() != tab_label(id) {
            previous.hide().map_err(|error| error.to_string())?;
        }
    }
    let mut registry = tabs().lock();
    if !registry.ids.iter().any(|existing| existing == id) {
        registry.ids.push(id.to_owned());
    }
    registry.active = Some(id.to_owned());
    Ok(())
}

/// Open or reuse a browser tab. Without `tab_id` the active tab is used; with
/// one, that tab is focused (and created if it does not exist yet).
pub async fn open(
    app: AppHandle,
    url: String,
    _goal: Option<String>,
    tab_id: Option<String>,
) -> Result<BrowserAgentStatus, String> {
    let parsed = parse_web_url(&url)?;
    let _transition = BROWSER_TRANSITION.lock().await;
    status_of(&app);
    let id = match tab_id {
        Some(id) if is_tab_id(&id) => id,
        Some(id) => return Err(format!("`{id}` is not a tab id (use t1..t{MAX_TABS})")),
        None => active_tab_id().unwrap_or_else(|| "t1".to_string()),
    };
    open_page(&app, &id, parsed.clone())?;
    show_in_dock(&app, &parsed);
    let mut status = status_of(&app);
    status.url = Some(parsed.to_string());
    Ok(status)
}

/// `browser_tabs`: list, open, focus or close a tab. The active tab is what the
/// rest of the `browser_*` tools drive, so a sequential agent can switch pages
/// without carrying a tab id through every call.
pub async fn tabs_tool(
    app: AppHandle,
    op: Option<String>,
    tab_id: Option<String>,
    url: Option<String>,
    _goal: Option<String>,
) -> Result<BrowserAgentStatus, String> {
    let op = op.unwrap_or_else(|| "list".to_string()).to_lowercase();
    match op.as_str() {
        "list" => Ok(status_of(&app)),
        "new" => {
            let url = url
                .as_deref()
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .ok_or_else(|| "browser_tabs new needs a url".to_string())?;
            let parsed = parse_web_url(url)?;
            let _transition = BROWSER_TRANSITION.lock().await;
            status_of(&app);
            let id = next_tab_id(&tabs().lock())
                .ok_or_else(|| format!("The agent browser already has {MAX_TABS} tabs."))?;
            open_page(&app, &id, parsed.clone())?;
            show_in_dock(&app, &parsed);
            let mut status = status_of(&app);
            status.url = Some(parsed.to_string());
            Ok(status)
        }
        "focus" => {
            let id = tab_id
                .filter(|id| is_tab_id(id))
                .or_else(active_tab_id)
                .ok_or_else(|| "No browser tab is open.".to_string())?;
            let _transition = BROWSER_TRANSITION.lock().await;
            let window = ensure_tab_window(&app, &id)?;
            activate_tab(&app, &id)?;
            let url = window.url().map_err(|error| error.to_string())?;
            show_in_dock(&app, &url);
            Ok(status_of(&app))
        }
        "close" => {
            let _transition = BROWSER_TRANSITION.lock().await;
            let id = tab_id
                .filter(|id| is_tab_id(id))
                .or_else(active_tab_id)
                .ok_or_else(|| "No browser tab is open.".to_string())?;
            let was_active = active_tab_id().as_deref() == Some(id.as_str());
            if let Ok(window) = ensure_tab_window(&app, &id) {
                window.hide().map_err(|error| error.to_string())?;
                window.destroy().map_err(|error| error.to_string())?;
            }
            {
                let mut registry = tabs().lock();
                registry.ids.retain(|existing| existing != &id);
                if was_active {
                    registry.active = registry.ids.first().cloned();
                }
            }
            if was_active {
                if let Some(url) = active_window(&app).and_then(|window| window.url().ok()) {
                    show_in_dock(&app, &url);
                } else {
                    let _ = app.emit_to("agent", "haru:embedded-browser-show", "");
                }
            }
            Ok(status_of(&app))
        }
        other => Err(format!(
            "Unknown browser_tabs op `{other}`. Use list, new, focus or close."
        )),
    }
}

pub async fn close(app: &AppHandle) -> Result<(), String> {
    let _transition = BROWSER_TRANSITION.lock().await;
    let ids = {
        let registry = tabs().lock();
        registry.ids.clone()
    };
    for id in ids {
        if let Some(window) = app.get_webview_window(&tab_label(&id)) {
            let _ = window.hide();
            let _ = window.destroy();
        }
    }
    let mut registry = tabs().lock();
    registry.ids.clear();
    registry.active = None;
    let _ = app.emit_to("agent", "haru:embedded-browser-show", "");
    Ok(())
}

pub fn status(app: &AppHandle) -> BrowserAgentStatus {
    status_of(app)
}

/// Capture the active (or named) tab to a PNG under the app data directory.
/// The image is intentionally **not** sent to the model: it is a local artifact
/// the UI/person can inspect, and returning binary data through a text tool
/// would be both huge and unreadable.
pub async fn screenshot(
    app: AppHandle,
    tab_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let id = tab_id
        .filter(|id| is_tab_id(id))
        .or_else(active_tab_id)
        .ok_or_else(|| "The agent browser is not open. Use browser_open first.".to_string())?;
    let window = {
        let _transition = BROWSER_TRANSITION.lock().await;
        let window = ensure_tab_window(&app, &id)?;
        activate_tab(&app, &id)?;
        if !window.is_visible().unwrap_or(false) {
            let url = window.url().map_err(|error| error.to_string())?;
            show_in_dock(&app, &url);
        }
        window
    };
    tokio::time::timeout(Duration::from_secs(4), async {
        while !window.is_visible().unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "Open the Browser panel to capture the shared page".to_string())?;
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Could not resolve the app data directory: {e}"))?
        .join("browser-screenshots");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let path = dir.join(format!(
        "{id}-{}.png",
        chrono::Utc::now().timestamp_millis()
    ));
    capture_window_png(&window, &path).await?;
    let bytes = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    crate::event_bus::publish(
        "agent-stream:browser_screenshot",
        serde_json::json!({
            "type": "browser_screenshot",
            "tab_id": id,
            "path": path.to_string_lossy(),
        }),
    );
    Ok(serde_json::json!({
        "ok": true,
        "tab_id": id,
        "path": path.to_string_lossy(),
        "bytes": bytes,
        "format": "png",
        "note": "Saved on this machine; the image itself is not sent to the model."
    }))
}

/// Maximum screenshot preview size returned to the WebView. Screenshots are
/// captured PNGs; this stops a corrupted or replaced file from turning a chat
/// transcript into a multi-hundred-megabyte data URL.
const MAX_SCREENSHOT_PREVIEW_BYTES: u64 = 12 * 1024 * 1024;

/// Read a browser screenshot back as a data URL for the chat transcript.
/// Confined to the app-data `browser-screenshots` directory and capped.
#[tauri::command]
pub fn browser_agent_screenshot_preview(app: AppHandle, path: String) -> Result<String, String> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Could not resolve the app data directory: {e}"))?
        .join("browser-screenshots");
    let root = root
        .canonicalize()
        .map_err(|e| format!("Could not resolve the screenshot directory: {e}"))?;
    let target = std::path::PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| format!("Could not read the screenshot: {e}"))?;
    if !target.starts_with(&root) {
        return Err("That path is not a browser screenshot.".to_string());
    }
    let meta =
        std::fs::metadata(&target).map_err(|e| format!("Could not read the screenshot: {e}"))?;
    if !meta.is_file() || meta.len() > MAX_SCREENSHOT_PREVIEW_BYTES {
        return Err("That screenshot is too large to show inline.".to_string());
    }
    let bytes =
        std::fs::read(&target).map_err(|e| format!("Could not read the screenshot: {e}"))?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:image/png;base64,{encoded}"))
}

#[cfg(windows)]
pub(super) async fn capture_window_png(
    window: &WebviewWindow,
    path: &std::path::Path,
) -> Result<(), String> {
    use webview2_com::CapturePreviewCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows::Win32::System::Com::{STGM_CREATE, STGM_SHARE_EXCLUSIVE, STGM_WRITE};
    use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;

    let path = path.to_path_buf();
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
    let sender = std::sync::Arc::new(parking_lot::Mutex::new(Some(tx)));
    let sender_for_handler = sender.clone();

    window
        .with_webview(move |webview| {
            let result = (|| -> Result<(), String> {
                let controller = webview.controller();
                let core = unsafe {
                    controller
                        .CoreWebView2()
                        .map_err(|e| format!("WebView2 core unavailable: {e}"))?
                };
                let wide: Vec<u16> = path
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                let stream = unsafe {
                    SHCreateStreamOnFileEx(
                        PCWSTR(wide.as_ptr()),
                        STGM_CREATE.0 | STGM_WRITE.0 | STGM_SHARE_EXCLUSIVE.0,
                        FILE_ATTRIBUTE_NORMAL.0,
                        true,
                        None::<&windows::Win32::System::Com::IStream>,
                    )
                    .map_err(|e| format!("Could not create the screenshot file: {e}"))?
                };
                // Keep the stream alive until the async capture completes; the
                // file is flushed when the last reference drops.
                let stream_for_handler = stream.clone();
                let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                    drop(stream_for_handler);
                    if let Some(tx) = sender_for_handler.lock().take() {
                        let _ = tx.send(result.map_err(|e| e.to_string()));
                    }
                    Ok(())
                }));
                unsafe {
                    core.CapturePreview(
                        COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                        &stream,
                        &handler,
                    )
                    .map_err(|e| format!("WebView2 capture failed: {e}"))?;
                }
                Ok(())
            })();
            if let Err(error) = result {
                if let Some(tx) = sender.lock().take() {
                    let _ = tx.send(Err(error));
                }
            }
        })
        .map_err(|e| format!("Could not reach the browser webview: {e}"))?;

    tokio::time::timeout(Duration::from_secs(8), rx)
        .await
        .map_err(|_| "The browser did not produce a screenshot in time".to_string())?
        .map_err(|_| "The browser closed before the screenshot completed".to_string())??;
    Ok(())
}

#[cfg(not(windows))]
pub(super) async fn capture_window_png(
    _window: &WebviewWindow,
    _path: &std::path::Path,
) -> Result<(), String> {
    Err(
        "Browser screenshots use the WebView2 capture API and are only available on Windows."
            .to_string(),
    )
}

// -- Tauri commands ----------------------------------------------------------
//
// The unit tests drive the pure functions above; the commands are thin so the
// webview surface and the agent tool surface can never drift.

#[tauri::command]
pub async fn browser_agent_open(
    app: AppHandle,
    url: String,
    goal: Option<String>,
    tab_id: Option<String>,
) -> Result<BrowserAgentStatus, String> {
    open(app, url, goal, tab_id).await
}

#[tauri::command]
pub async fn browser_agent_tabs(
    app: AppHandle,
    op: Option<String>,
    tab_id: Option<String>,
    url: Option<String>,
    goal: Option<String>,
) -> Result<BrowserAgentStatus, String> {
    tabs_tool(app, op, tab_id, url, goal).await
}

#[tauri::command]
pub async fn browser_agent_close(app: AppHandle) -> Result<(), String> {
    close(&app).await
}

#[tauri::command]
pub fn browser_agent_status(app: AppHandle) -> BrowserAgentStatus {
    status(&app)
}

#[tauri::command]
pub async fn browser_agent_screenshot(
    app: AppHandle,
    tab_id: Option<String>,
) -> Result<serde_json::Value, String> {
    screenshot(app, tab_id).await
}

#[tauri::command]
pub async fn browser_agent_snapshot(
    app: AppHandle,
    max_chars: Option<usize>,
) -> Result<BrowserSnapshot, String> {
    snapshot(app, max_chars).await
}

#[tauri::command]
pub async fn browser_agent_click(
    app: AppHandle,
    selector: Option<String>,
    ref_id: Option<String>,
) -> Result<serde_json::Value, String> {
    click(app, BrowserTarget::new(selector, ref_id)?).await
}

#[tauri::command]
pub async fn browser_agent_type(
    app: AppHandle,
    text: String,
    selector: Option<String>,
    ref_id: Option<String>,
    submit: Option<bool>,
) -> Result<serde_json::Value, String> {
    type_text(
        app,
        BrowserTarget::new(selector, ref_id)?,
        text,
        submit.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn browser_agent_press(
    app: AppHandle,
    key: String,
    selector: Option<String>,
    ref_id: Option<String>,
    submit: Option<bool>,
) -> Result<serde_json::Value, String> {
    let target = match (selector, ref_id) {
        (None, None) => None,
        (selector, ref_id) => Some(BrowserTarget::new(selector, ref_id)?),
    };
    press(app, target, key, submit.unwrap_or(false)).await
}

#[tauri::command]
pub async fn browser_agent_hover(
    app: AppHandle,
    selector: Option<String>,
    ref_id: Option<String>,
) -> Result<serde_json::Value, String> {
    hover(app, BrowserTarget::new(selector, ref_id)?).await
}

#[tauri::command]
pub async fn browser_agent_select(
    app: AppHandle,
    value: String,
    selector: Option<String>,
    ref_id: Option<String>,
) -> Result<serde_json::Value, String> {
    select(app, BrowserTarget::new(selector, ref_id)?, value).await
}

#[tauri::command]
pub async fn browser_agent_check(
    app: AppHandle,
    checked: Option<bool>,
    selector: Option<String>,
    ref_id: Option<String>,
) -> Result<serde_json::Value, String> {
    check(
        app,
        BrowserTarget::new(selector, ref_id)?,
        checked.unwrap_or(true),
    )
    .await
}

#[tauri::command]
pub async fn browser_agent_scroll(
    app: AppHandle,
    x: Option<i64>,
    y: Option<i64>,
    selector: Option<String>,
    ref_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let target = match (selector, ref_id) {
        (None, None) => None,
        (selector, ref_id) => Some(BrowserTarget::new(selector, ref_id)?),
    };
    scroll(app, target, x, y).await
}

#[tauri::command]
pub async fn browser_agent_evaluate(
    app: AppHandle,
    script: String,
) -> Result<serde_json::Value, String> {
    evaluate(app, script).await
}

#[tauri::command]
pub async fn browser_agent_pick(
    app: AppHandle,
    action: Option<String>,
) -> Result<serde_json::Value, String> {
    picker(app, action.as_deref().unwrap_or("start")).await
}

#[tauri::command]
pub async fn browser_agent_pick_result(app: AppHandle) -> Result<serde_json::Value, String> {
    picker_result(app).await
}

#[tauri::command]
pub async fn browser_agent_find(
    app: AppHandle,
    query: String,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    find(app, query, limit).await
}

#[tauri::command]
pub async fn browser_agent_console(
    app: AppHandle,
    level: Option<String>,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    console(app, level, limit).await
}

#[tauri::command]
pub async fn browser_agent_network(
    app: AppHandle,
    limit: Option<usize>,
    include_body: Option<bool>,
) -> Result<serde_json::Value, String> {
    network(app, limit, include_body).await
}

#[tauri::command]
pub async fn browser_agent_wait(
    app: AppHandle,
    selector: Option<String>,
    text: Option<String>,
    url_contains: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<serde_json::Value, String> {
    wait_for(app, selector, text, url_contains, timeout_ms).await
}

#[tauri::command]
pub async fn browser_agent_perf(
    app: AppHandle,
    op: String,
    duration_ms: Option<u64>,
) -> Result<serde_json::Value, String> {
    performance(app, &op, duration_ms).await
}

#[tauri::command]
pub async fn browser_agent_drag(
    app: AppHandle,
    from_selector: Option<String>,
    from_ref: Option<String>,
    to_selector: Option<String>,
    to_ref: Option<String>,
    mode: Option<String>,
) -> Result<serde_json::Value, String> {
    let from = BrowserTarget::new(from_selector, from_ref)?;
    let to = BrowserTarget::new(to_selector, to_ref)?;
    drag(app, from, to, mode).await
}

fn ensure_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    let id = active_tab_id()
        .ok_or_else(|| "The agent browser is not open. Use browser_open first.".to_string())?;
    ensure_tab_window(app, &id)
}

/// Evaluate an expression and decode its JSON result. `eval_with_callback`
/// hands back whatever the expression returned; our scripts return a JSON
/// string, so both the string and a direct object are accepted.
async fn eval_json(window: &WebviewWindow, script: String) -> Result<serde_json::Value, String> {
    if script.chars().count() > MAX_SCRIPT_CHARS {
        return Err("The browser script is too large.".to_string());
    }
    let (tx, rx) = tokio::sync::oneshot::channel::<String>();
    let tx = std::sync::Arc::new(parking_lot::Mutex::new(Some(tx)));
    let tx_for_callback = tx.clone();
    window
        .eval_with_callback(script, move |raw| {
            if let Some(sender) = tx_for_callback.lock().take() {
                let _ = sender.send(raw);
            }
        })
        .map_err(|e| format!("Could not evaluate in the agent browser: {e}"))?;
    let raw = tokio::time::timeout(EVAL_TIMEOUT, rx)
        .await
        .map_err(|_| "The agent browser did not answer in time".to_string())?
        .map_err(|_| "The agent browser closed".to_string())?;
    if raw.len() > MAX_RESULT_CHARS {
        return Err(format!(
            "The browser result is larger than {MAX_RESULT_CHARS} characters. Ask for less."
        ));
    }
    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("Browser result was not JSON: {e}"))?;
    match value {
        serde_json::Value::String(inner) => serde_json::from_str(&inner)
            .map_err(|e| format!("Browser result was not JSON inside a string: {e}")),
        other => Ok(other),
    }
}

pub async fn snapshot(app: AppHandle, max_chars: Option<usize>) -> Result<BrowserSnapshot, String> {
    let window = ensure_window(&app)?;
    let max = max_chars.unwrap_or(6_000).clamp(1_000, 20_000);
    let script = SNAPSHOT_JS
        .replace("__MAX__", &max.to_string())
        .replace("__MAX_ELEMENTS__", &MAX_ELEMENTS.to_string());
    let value = eval_json(&window, script).await?;
    serde_json::from_value(value).map_err(|e| format!("Unexpected browser snapshot shape: {e}"))
}

pub async fn click(app: AppHandle, target: BrowserTarget) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let script = format!(
        "(() => {{ const el = {locator}; if (!el) return JSON.stringify({{ ok: false, error: 'target not found; take a fresh browser_snapshot' }}); el.scrollIntoView({{ block: 'center', inline: 'center' }}); el.focus({{ preventScroll: true }}); el.click(); return JSON.stringify({{ ok: true, url: location.href }}); }})()",
        locator = target.js_locator()
    );
    eval_json(&window, script).await
}

pub async fn type_text(
    app: AppHandle,
    target: BrowserTarget,
    text: String,
    submit: bool,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    if text.chars().count() > 16_384 {
        return Err("The text is longer than 16384 characters.".to_string());
    }
    let script = format!(
        "(() => {{ const el = {locator}; if (!el) return JSON.stringify({{ ok: false, error: 'target not found; take a fresh browser_snapshot' }}); el.scrollIntoView({{ block: 'center' }}); el.focus({{ preventScroll: true }}); const text = {text}; if (el.tagName === 'TEXTAREA') {{ const setter = Object.getOwnPropertyDescriptor(window.HTMLTextAreaElement.prototype, 'value'); if (setter && setter.set) setter.set.call(el, text); else el.value = text; }} else if (el.tagName === 'INPUT') {{ const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value'); if (setter && setter.set) setter.set.call(el, text); else el.value = text; }} else {{ el.textContent = text; }} el.dispatchEvent(new Event('input', {{ bubbles: true }})); el.dispatchEvent(new Event('change', {{ bubbles: true }})); if ({submit}) {{ if (el.form && el.form.requestSubmit) el.form.requestSubmit(); else el.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', bubbles: true }})); }} return JSON.stringify({{ ok: true, url: location.href }}); }})()",
        locator = target.js_locator(),
        text = json_string(&text),
        submit = submit
    );
    eval_json(&window, script).await
}

pub async fn press(
    app: AppHandle,
    target: Option<BrowserTarget>,
    key: String,
    submit: bool,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    if key.len() > 64 {
        return Err("The key name is longer than 64 characters.".to_string());
    }
    let locator = target
        .map(|t| t.js_locator())
        .unwrap_or_else(|| "document.activeElement || document.body".to_string());
    let script = format!(
        "(() => {{ const el = {locator}; if (!el) return JSON.stringify({{ ok: false, error: 'target not found' }}); el.focus({{ preventScroll: true }}); const key = {key}; const opts = {{ key, code: key, bubbles: true, cancelable: true }}; el.dispatchEvent(new KeyboardEvent('keydown', opts)); el.dispatchEvent(new KeyboardEvent('keypress', opts)); el.dispatchEvent(new KeyboardEvent('keyup', opts)); if ({submit} && el.form && el.form.requestSubmit) el.form.requestSubmit(); return JSON.stringify({{ ok: true, url: location.href }}); }})()",
        locator = locator,
        key = json_string(&key),
        submit = submit
    );
    eval_json(&window, script).await
}

pub async fn hover(app: AppHandle, target: BrowserTarget) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let script = format!(
        "(() => {{ const el = {locator}; if (!el) return JSON.stringify({{ ok: false, error: 'target not found; take a fresh browser_snapshot' }}); el.scrollIntoView({{ block: 'center' }}); const opts = {{ bubbles: true, cancelable: true }}; el.dispatchEvent(new MouseEvent('mouseover', opts)); el.dispatchEvent(new MouseEvent('mouseenter', opts)); el.dispatchEvent(new MouseEvent('mousemove', opts)); return JSON.stringify({{ ok: true, url: location.href }}); }})()",
        locator = target.js_locator()
    );
    eval_json(&window, script).await
}

pub async fn select(
    app: AppHandle,
    target: BrowserTarget,
    value: String,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let script = format!(
        "(() => {{ const el = {locator}; if (!el) return JSON.stringify({{ ok: false, error: 'target not found; take a fresh browser_snapshot' }}); if (el.tagName !== 'SELECT') return JSON.stringify({{ ok: false, error: 'target is not a select element' }}); el.value = {value}; el.dispatchEvent(new Event('input', {{ bubbles: true }})); el.dispatchEvent(new Event('change', {{ bubbles: true }})); return JSON.stringify({{ ok: true, value: el.value }}); }})()",
        locator = target.js_locator(),
        value = json_string(&value)
    );
    eval_json(&window, script).await
}

pub async fn check(
    app: AppHandle,
    target: BrowserTarget,
    checked: bool,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let script = format!(
        "(() => {{ const el = {locator}; if (!el) return JSON.stringify({{ ok: false, error: 'target not found; take a fresh browser_snapshot' }}); if (!('checked' in el)) return JSON.stringify({{ ok: false, error: 'target is not a checkbox or radio' }}); if (el.checked !== {checked}) el.click(); return JSON.stringify({{ ok: true, checked: el.checked }}); }})()",
        locator = target.js_locator(),
        checked = checked
    );
    eval_json(&window, script).await
}

pub async fn scroll(
    app: AppHandle,
    target: Option<BrowserTarget>,
    x: Option<i64>,
    y: Option<i64>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    if let Some(target) = target {
        let script = format!(
            "(() => {{ const el = {locator}; if (!el) return JSON.stringify({{ ok: false, error: 'target not found' }}); el.scrollIntoView({{ block: 'center', behavior: 'instant' }}); return JSON.stringify({{ ok: true }}); }})()",
            locator = target.js_locator()
        );
        return eval_json(&window, script).await;
    }
    let dx = x.unwrap_or(0).clamp(-20_000, 20_000);
    let dy = y.unwrap_or(0).clamp(-20_000, 20_000);
    let script = format!(
        "(() => {{ window.scrollBy({{ left: {dx}, top: {dy}, behavior: 'instant' }}); return JSON.stringify({{ ok: true, x: window.scrollX, y: window.scrollY }}); }})()"
    );
    eval_json(&window, script).await
}

/// Element picker for the agent browser.
///
/// The picker runs inside the agent browser's page (the same `eval` channel the
/// tools use) and stores one selection on `window.__haruPick`. The panel starts
/// it, the person clicks an element in the browser window, and the panel reads
/// the result. The result carries a snapshot-style `ref` as well as a CSS
/// selector, so a picked element can be handed straight to `browser_click`.
const PICKER_START_JS: &str = r#"(() => {
  if (window.__haruPicker && window.__haruPicker.enable) {
    window.__haruPicker.enable();
    return JSON.stringify({ ok: true, already: true });
  }
  const box = document.createElement('div');
  box.id = '__haru-picker-box';
  Object.assign(box.style, { position: 'fixed', zIndex: '2147483646', pointerEvents: 'none',
    border: '2px solid #22d3ee', background: 'rgba(34,211,238,0.10)', borderRadius: '2px', display: 'none' });
  const label = document.createElement('div');
  label.id = '__haru-picker-label';
  Object.assign(label.style, { position: 'fixed', zIndex: '2147483647', pointerEvents: 'none',
    background: '#0b1220', color: '#e5e7eb', font: '11px/1.4 ui-monospace,monospace',
    padding: '3px 6px', borderRadius: '4px', maxWidth: '70vw', overflow: 'hidden',
    textOverflow: 'ellipsis', whiteSpace: 'nowrap', display: 'none' });
  document.documentElement.appendChild(box);
  document.documentElement.appendChild(label);

  const selectorFor = (el) => {
    if (!el || el.nodeType !== 1) return '';
    if (el.id) return '#' + CSS.escape(el.id);
    const parts = [];
    let node = el;
    while (node && node.nodeType === 1 && parts.length < 5) {
      let part = node.tagName.toLowerCase();
      const classes = Array.from(node.classList || []).filter((name) => name && name.length < 48).slice(0, 2);
      if (classes.length) part += '.' + classes.map((name) => CSS.escape(name)).join('.');
      const parent = node.parentElement;
      if (parent) {
        const peers = Array.from(parent.children).filter((child) => child.tagName === node.tagName);
        if (peers.length > 1) part += ':nth-of-type(' + (peers.indexOf(node) + 1) + ')';
      }
      parts.unshift(part);
      if (node === document.body) break;
      node = parent;
    }
    return parts.join(' > ');
  };

  const state = { on: false, last: null };
  const move = (event) => {
    if (!state.on) return;
    const el = document.elementFromPoint(event.clientX, event.clientY);
    if (!el || el === box || el === label) return;
    state.last = el;
    const rect = el.getBoundingClientRect();
    box.style.display = 'block';
    box.style.left = rect.left + 'px';
    box.style.top = rect.top + 'px';
    box.style.width = rect.width + 'px';
    box.style.height = rect.height + 'px';
    label.style.display = 'block';
    label.style.left = Math.max(4, rect.left) + 'px';
    label.style.top = Math.max(4, rect.top - 22) + 'px';
    label.textContent = el.tagName.toLowerCase() + ' ' + selectorFor(el);
  };
  const stop = () => {
    state.on = false;
    box.style.display = 'none';
    label.style.display = 'none';
    document.removeEventListener('mousemove', move, true);
    document.removeEventListener('click', finish, true);
    document.removeEventListener('keydown', key, true);
  };
  const finish = (event) => {
    if (!state.on) return;
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation();
    const el = document.elementFromPoint(event.clientX, event.clientY) || state.last;
    if (!el) { stop(); return; }
    const rect = el.getBoundingClientRect();
    const css = getComputedStyle(el);
    const browser = window.__haruBrowser;
    let ref = el.getAttribute('data-haru-ref');
    if (!ref) {
      const seq = browser ? (++browser.refSeq) : ((window.__haruPickSeq = (window.__haruPickSeq || 0) + 1));
      ref = 'e' + seq;
      el.setAttribute('data-haru-ref', ref);
    }
    window.__haruPick = {
      ref,
      selector: selectorFor(el),
      tag: el.tagName.toLowerCase(),
      text: String(el.innerText || el.getAttribute('aria-label') || '').replace(/\s+/g, ' ').trim().slice(0, 300),
      id: el.id || null,
      classes: Array.from(el.classList || []).slice(0, 8),
      rect: { x: Math.round(rect.x), y: Math.round(rect.y), width: Math.round(rect.width), height: Math.round(rect.height) },
      styles: { display: css.display, position: css.position, color: css.color, background: css.backgroundColor, fontFamily: css.fontFamily, fontSize: css.fontSize },
      url: location.href,
      title: document.title
    };
    // The DOM is shared across WebView2 script worlds; `window` is not always.
    // The panel reads this attribute, so a pick survives that boundary.
    document.documentElement.setAttribute('data-haru-pick', JSON.stringify(window.__haruPick));
    stop();
  };
  const key = (event) => { if (event.key === 'Escape') stop(); };
  const enable = () => {
    state.on = true;
    document.documentElement.removeAttribute('data-haru-pick');
    document.addEventListener('mousemove', move, true);
    document.addEventListener('click', finish, true);
    document.addEventListener('keydown', key, true);
  };
  window.__haruPicker = { enable, stop, state };
  enable();
  return JSON.stringify({ ok: true });
})()"#;

const PICKER_STOP_JS: &str = r#"(() => {
  if (window.__haruPicker && window.__haruPicker.stop) window.__haruPicker.stop();
  return JSON.stringify({ ok: true });
})()"#;

const PICKER_RESULT_JS: &str = r#"(() => {
  const root = document.documentElement;
  const raw = root.getAttribute('data-haru-pick');
  let picked = null;
  if (raw) {
    try { picked = JSON.parse(raw); } catch (error) { picked = null; }
    root.removeAttribute('data-haru-pick');
  }
  if (!picked && window.__haruPick) picked = window.__haruPick;
  window.__haruPick = null;
  return JSON.stringify({ ok: true, picked });
})()"#;

pub async fn picker(app: AppHandle, action: &str) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let script = match action.trim().to_ascii_lowercase().as_str() {
        "stop" | "cancel" => PICKER_STOP_JS,
        "start" | "enable" | "" => PICKER_START_JS,
        other => return Err(format!("browser pick: unknown action '{other}'")),
    };
    eval_json(&window, script.to_string()).await
}

pub async fn picker_result(app: AppHandle) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    eval_json(&window, PICKER_RESULT_JS.to_string()).await
}

/// Prepare the embedded browser frame before React creates it. WebView2 runs
/// document-created scripts inside frames, including cross-origin previews.
#[tauri::command]
pub async fn browser_install_preview_picker(window: WebviewWindow) -> Result<(), String> {
    if window.label() != "agent" {
        return Err("The preview picker belongs to the agent window.".into());
    }
    #[cfg(not(windows))]
    return Err("In-pane element picking requires WebView2 on Windows.".into());

    #[cfg(windows)]
    {
        use webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler;
        use windows::core::PCWSTR;

        let origin = window
            .url()
            .map_err(|err| err.to_string())?
            .origin()
            .ascii_serialization();
        if origin == "null" {
            return Err("Could not identify the HARU preview host.".into());
        }
        let origin = json_string(&origin);
        let script = format!(
            r#"(() => {{
              if (window.parent !== window.top || window.parent === window) return;
              let timer;
              window.addEventListener('message', (event) => {{
                const request = event.data;
                if (event.source !== window.parent || event.origin !== {origin}
                    || request?.channel !== 'haru:preview-picker' || typeof request.id !== 'string') return;
                if (request.action === 'stop') {{
                  window.clearInterval(timer);
                  {PICKER_STOP_JS};
                  return;
                }}
                if (request.action !== 'start') return;
                window.clearInterval(timer);
                {PICKER_START_JS};
                const reply = (picked) => window.parent.postMessage({{
                  channel: 'haru:preview-picker-result', id: request.id, picked,
                }}, {origin});
                timer = window.setInterval(() => {{
                  if (window.__haruPicker?.state.on) return;
                  window.clearInterval(timer);
                  const {{ picked }} = JSON.parse({PICKER_RESULT_JS});
                  reply(picked);
                }}, 100);
              }});
            }})()"#
        );
        let wide: Vec<u16> = script.encode_utf16().chain(std::iter::once(0)).collect();
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        let sender = std::sync::Arc::new(parking_lot::Mutex::new(Some(tx)));
        window
            .with_webview(move |webview| {
                let complete = sender.clone();
                let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(
                    Box::new(move |result, _| {
                        if let Some(tx) = complete.lock().take() {
                            let _ = tx.send(result.map_err(|err| err.to_string()));
                        }
                        Ok(())
                    }),
                );
                let registered = unsafe {
                    webview.controller().CoreWebView2().and_then(|core| {
                        core.AddScriptToExecuteOnDocumentCreated(PCWSTR(wide.as_ptr()), &handler)
                    })
                };
                if let Err(err) = registered {
                    if let Some(tx) = sender.lock().take() {
                        let _ = tx.send(Err(err.to_string()));
                    }
                }
            })
            .map_err(|err| err.to_string())?;
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .map_err(|_| "The preview picker could not initialize in time.".to_string())?
            .map_err(|_| {
                "The agent window closed before the preview picker initialized.".to_string()
            })?
    }
}

pub async fn evaluate(app: AppHandle, script: String) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    if script.trim().is_empty() {
        return Err("browser_evaluate needs a script.".to_string());
    }
    if script.chars().count() > 20_000 {
        return Err("The script is longer than 20000 characters.".to_string());
    }
    // `eval_with_callback` executes as DevTools would, so this avoids page CSP.
    // A script with declarations or `return` needs a function body; everything
    // else is an expression, including `await fetch(...)`.
    let looks_like_statements = script.contains("return ")
        || script.contains("const ")
        || script.contains("let ")
        || script.contains("var ")
        || script.trim_start().starts_with('{');
    let program = if looks_like_statements {
        format!("(async () => {{\n{script}\n}})()")
    } else {
        format!("(async () => ({script}))()")
    };
    let wrapped = format!(
        r#"(async () => {{
  try {{
    const value = await ({program});
    let json;
    try {{ json = JSON.stringify(value === undefined ? null : value); }}
    catch (encodeError) {{ json = JSON.stringify(String(value)); }}
    if (json === undefined) json = 'null';
    if (json.length > 100000) json = json.slice(0, 100000);
    return JSON.stringify({{ ok: true, value: JSON.parse(json) }});
  }} catch (error) {{
    return JSON.stringify({{ ok: false, error: String(error && error.stack || error) }});
  }}
}})()"#,
        program = program
    );
    eval_json(&window, wrapped).await
}

pub async fn find(
    app: AppHandle,
    query: String,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let query = query.trim();
    if query.is_empty() {
        return Err("browser_find needs text to look for.".to_string());
    }
    let limit = limit.unwrap_or(20).clamp(1, 50);
    let script = format!(
        "(() => {{ const query = {query}.toLowerCase(); const state = window.__haruBrowser; let seq = (state && state.refSeq) || 0; const out = []; const all = document.querySelectorAll('body *'); for (const el of all) {{ if (out.length >= {limit}) break; if (el.children.length > 3) continue; const text = (el.innerText || '').replace(/\\s+/g, ' ').trim(); if (!text || text.length > 500) continue; if (!text.toLowerCase().includes(query)) continue; const style = getComputedStyle(el); const rect = el.getBoundingClientRect(); if (style.display === 'none' || style.visibility === 'hidden' || rect.width === 0 || rect.height === 0) continue; let ref = el.getAttribute('data-haru-ref'); if (!ref) {{ ref = 'e' + (++seq); el.setAttribute('data-haru-ref', ref); }} out.push({{ ref, text: text.slice(0, 300), tag: el.tagName.toLowerCase() }}); }} if (state) state.refSeq = seq; return JSON.stringify({{ ok: true, matches: out }}); }})()",
        query = json_string(query),
        limit = limit
    );
    eval_json(&window, script).await
}

/// The page script behind `browser_console`. Kept separate from the eval call so
/// the returned shape (messages + errors + dialogs) is testable without a
/// webview.
fn console_query_script(level: &str, limit: usize) -> String {
    format!(
        "(() => {{ const s = window.__haruBrowser; if (!s) return JSON.stringify({{ ok: false, error: 'the capture script is not installed; reopen the agent browser' }}); const level = {level}; const items = s.console.filter(m => !level || m.level === level).slice(-{limit}); return JSON.stringify({{ ok: true, messages: items, errors: s.errors.slice(-20), dialogs: s.dialogs.slice(-20) }}); }})()",
        level = json_string(level),
    )
}

pub async fn console(
    app: AppHandle,
    level: Option<String>,
    limit: Option<usize>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let limit = limit.unwrap_or(80).clamp(1, 200);
    let level = level.unwrap_or_default().to_lowercase();
    let script = console_query_script(&level, limit);
    eval_json(&window, script).await
}

/// The page script behind `browser_network`. Bodies are removed unless
/// `include_body` is set, so the default tool result stays small and a page
/// response is never returned by accident.
fn network_query_script(limit: usize, include_body: bool) -> String {
    format!(
        "(() => {{ const s = window.__haruBrowser; if (!s) return JSON.stringify({{ ok: false, error: 'the capture script is not installed; reopen the agent browser' }}); const includeBody = {include_body}; const items = s.network.slice(-{limit}).map((r) => {{ const copy = Object.assign({{}}, r); if (!includeBody) delete copy.body; return copy; }}); return JSON.stringify({{ ok: true, requests: items }}); }})()",
    )
}

pub async fn network(
    app: AppHandle,
    limit: Option<usize>,
    include_body: Option<bool>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let limit = limit.unwrap_or(80).clamp(1, 200);
    let include_body = include_body.unwrap_or(false);
    let script = network_query_script(limit, include_body);
    eval_json(&window, script).await
}

/// Wait until the page is complete and one of the optional conditions holds.
/// Rust polls because `document.readyState` and selectors can change between
/// evaluations; a single long-lived JS promise could outlive the webview.
pub async fn wait_for(
    app: AppHandle,
    selector: Option<String>,
    text: Option<String>,
    url_contains: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(10_000).clamp(500, 60_000));
    let selector = selector
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let text = text.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let url_contains = url_contains
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let checks = format!(
        "const ready = document.readyState === 'complete'; const selector = {selector}; const text = {text}; const urlContains = {url}; const selectorFound = !selector || !!document.querySelector(selector); const textFound = !text || ((document.body && document.body.innerText) || '').includes(text); const urlFound = !urlContains || location.href.includes(urlContains); return JSON.stringify({{ ready, selector_found: selectorFound, text_found: textFound, url_found: urlFound, url: location.href, title: document.title }});",
        selector = selector
            .as_deref()
            .map(json_string)
            .unwrap_or_else(|| "null".to_string()),
        text = text
            .as_deref()
            .map(json_string)
            .unwrap_or_else(|| "null".to_string()),
        url = url_contains
            .as_deref()
            .map(json_string)
            .unwrap_or_else(|| "null".to_string()),
    );
    let script = format!("(() => {{ {checks} }})()");
    let deadline = std::time::Instant::now() + timeout;
    let mut last = serde_json::json!({});
    loop {
        if let Ok(value) = eval_json(&window, script.clone()).await {
            last = value;
            let ready = last.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
            let selector_found = last
                .get("selector_found")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let text_found = last
                .get("text_found")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let url_found = last
                .get("url_found")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if ready && selector_found && text_found && url_found {
                return Ok(serde_json::json!({ "met": true, "page": last }));
            }
        }
        if std::time::Instant::now() >= deadline {
            return Ok(serde_json::json!({ "met": false, "page": last }));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

// -- Dialogs, uploads and frames --------------------------------------------
//
// These three are pure page-contract helpers so the script shapes are testable
// without a webview. The async functions only add the window handle.

/// The dialog modes the model may ask for. `auto` is the safe default and the
/// pre-policy behaviour, so a missing or unknown action never unblocks a modal.
pub fn normalize_dialog_action(action: &str) -> Result<&'static str, String> {
    match action.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok("auto"),
        "accept" => Ok("accept"),
        "dismiss" => Ok("dismiss"),
        other => Err(format!(
            "Unknown dialog action `{other}`. Use auto (default), accept or dismiss."
        )),
    }
}

/// The page script behind `browser_dialog`. It stores the policy on
/// `window.__haruBrowser` so the injected alert/confirm/prompt wrappers read it
/// at call time; nothing is queued and no page text is returned.
pub fn dialog_policy_script(action: &str, prompt_text: Option<&str>) -> Result<String, String> {
    let mode = normalize_dialog_action(action)?;
    let prompt = match prompt_text.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => {
            if text.chars().count() > MAX_DIALOG_PROMPT_CHARS {
                return Err(format!(
                    "prompt_text is longer than {MAX_DIALOG_PROMPT_CHARS} characters."
                ));
            }
            if text.contains('\0') {
                return Err("prompt_text contains a NUL byte.".to_string());
            }
            json_string(text)
        }
        None => "null".to_string(),
    };
    Ok(format!(
        "(() => {{ const s = window.__haruBrowser; if (!s) return JSON.stringify({{ ok: false, error: 'the capture script is not installed; reopen the agent browser' }}); s.dialogPolicy = {{ mode: {mode}, promptText: {prompt} }}; return JSON.stringify({{ ok: true, policy: s.dialogPolicy, note: 'Per document: a navigation resets the policy to auto.' }}); }})()",
        mode = json_string(mode),
        prompt = prompt
    ))
}

pub async fn dialog(
    app: AppHandle,
    action: String,
    prompt_text: Option<String>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let script = dialog_policy_script(&action, prompt_text.as_deref())?;
    eval_json(&window, script).await
}

/// One file the agent wants to attach. Paths stay in Rust; only the name and
/// bytes cross into the page.
#[derive(Debug, Clone)]
struct UploadFile {
    path: std::path::PathBuf,
    name: String,
    mime: String,
    bytes: Vec<u8>,
}

fn mime_for_name(name: &str) -> &'static str {
    let extension = std::path::Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" | "cjs" => "text/javascript",
        "ts" | "tsx" => "text/plain",
        "json" => "application/json",
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

/// Resolve one upload path inside the project sandbox. Rejects escapes,
/// symlinks, directories, non-files and anything over the per-file cap before
/// a single byte is read into the page.
fn upload_file(sandbox_root: &str, raw: &str) -> Result<UploadFile, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("An upload path is empty.".to_string());
    }
    if raw.chars().count() > 4096 {
        return Err("An upload path is longer than 4096 characters.".to_string());
    }
    if raw.contains('\0') {
        return Err("An upload path contains a NUL byte.".to_string());
    }
    let root = crate::agent_tools::clean(sandbox_root);
    let candidate = if std::path::Path::new(raw).is_absolute() {
        std::path::PathBuf::from(raw)
    } else {
        root.join(raw)
    };
    // `symlink_metadata` inspects the link itself, so a link that points into
    // the project is still refused: the page would end up with a target the
    // model did not name.
    let meta =
        std::fs::symlink_metadata(&candidate).map_err(|e| format!("Cannot read `{raw}`: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "`{raw}` is a symbolic link; browser_upload only sends real files inside the project."
        ));
    }
    if meta.is_dir() {
        return Err(format!(
            "`{raw}` is a directory; browser_upload takes files."
        ));
    }
    if !meta.is_file() {
        return Err(format!("`{raw}` is not a regular file."));
    }
    if meta.len() > MAX_UPLOAD_BYTES {
        return Err(format!(
            "`{raw}` is {} bytes; the limit is {MAX_UPLOAD_BYTES} bytes per file.",
            meta.len()
        ));
    }
    let canonical = candidate
        .canonicalize()
        .map_err(|e| format!("Cannot resolve `{raw}`: {e}"))?;
    crate::agent_tools::check_scope(&canonical, sandbox_root)?;
    let bytes = std::fs::read(&canonical).map_err(|e| format!("Cannot read `{raw}`: {e}"))?;
    // The size was checked before the read; check the bytes that actually
    // arrived too, in case the file grew between the two calls.
    if bytes.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(format!(
            "`{raw}` grew past {MAX_UPLOAD_BYTES} bytes while being read; refusing it."
        ));
    }
    let name = canonical
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "upload.bin".to_string());
    let mime = mime_for_name(&name).to_string();
    Ok(UploadFile {
        path: canonical,
        name,
        mime,
        bytes,
    })
}

fn upload_begin_script() -> String {
    "(() => { const s = window.__haruBrowser; if (!s) return JSON.stringify({ ok: false, error: 'the capture script is not installed; reopen the agent browser' }); s.upload = { files: [] }; return JSON.stringify({ ok: true }); })()".to_string()
}

fn upload_file_script(index: usize, name: &str, mime: &str, size: usize) -> String {
    format!(
        "(() => {{ const s = window.__haruBrowser; if (!s || !s.upload) return JSON.stringify({{ ok: false, error: 'no upload session; call browser_upload again' }}); s.upload.files[{index}] = {{ name: {name}, type: {mime}, size: {size}, parts: [] }}; return JSON.stringify({{ ok: true }}); }})()",
        name = json_string(name),
        mime = json_string(mime),
    )
}

/// Decode one base64 slice in the page and append the bytes to the staged file.
/// Chunking keeps every eval script under `MAX_SCRIPT_CHARS`; a single 5 MiB
/// file would otherwise need a 6.7 MiB script.
fn upload_chunk_script(index: usize, base64_chunk: &str) -> String {
    format!(
        "(() => {{ const s = window.__haruBrowser; if (!s || !s.upload || !s.upload.files[{index}]) return JSON.stringify({{ ok: false, error: 'upload staging was lost; call browser_upload again' }}); const binary = atob({chunk}); const bytes = new Uint8Array(binary.length); for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i); s.upload.files[{index}].parts.push(bytes); return JSON.stringify({{ ok: true, staged: binary.length }}); }})()",
        chunk = json_string(base64_chunk),
    )
}

/// Locator for the file input: an explicit ref, a CSS selector, or the first
/// visible `<input type=file>` (falling back to the first one, since styled
/// upload buttons often keep the real input hidden).
fn upload_target_locator(selector: Option<&str>, ref_id: Option<&str>) -> String {
    if let Some(ref_id) = ref_id {
        format!("document.querySelector('[data-haru-ref=\"{ref_id}\"]')")
    } else if let Some(selector) = selector {
        format!("document.querySelector({})", json_string(selector))
    } else {
        "(() => { const all = Array.from(document.querySelectorAll('input[type=file]')); for (const el of all) { const style = getComputedStyle(el); const rect = el.getBoundingClientRect(); if (style.display !== 'none' && style.visibility !== 'hidden' && rect.width > 0 && rect.height > 0) return el; } return all[0] || null; })()".to_string()
    }
}

fn upload_commit_script(locator: &str) -> String {
    format!(
        r#"(() => {{
  const s = window.__haruBrowser;
  if (!s || !s.upload) return JSON.stringify({{ ok: false, error: 'no upload session; call browser_upload again' }});
  const staged = s.upload.files || [];
  if (!staged.length) {{ s.upload = null; return JSON.stringify({{ ok: false, error: 'nothing was staged' }}); }}
  const input = {locator};
  if (!input) {{ s.upload = null; return JSON.stringify({{ ok: false, error: 'no file input found; take a browser_snapshot and pass ref or selector' }}); }}
  if (input.tagName !== 'INPUT' || String(input.type || '').toLowerCase() !== 'file') {{
    s.upload = null;
    return JSON.stringify({{ ok: false, error: 'the target is not an <input type=file>' }});
  }}
  const files = [];
  for (const item of staged) files.push(new File(item.parts, item.name, {{ type: item.type || 'application/octet-stream' }}));
  const transfer = new DataTransfer();
  for (const file of files) transfer.items.add(file);
  let assigned = true;
  try {{ input.files = transfer.files; }} catch (error) {{ assigned = false; }}
  const applied = Boolean(input.files) && input.files.length === files.length;
  let ref = input.getAttribute('data-haru-ref');
  if (!ref) {{ const seq = (s.refSeq || 0) + 1; ref = 'e' + seq; s.refSeq = seq; input.setAttribute('data-haru-ref', ref); }}
  input.dispatchEvent(new Event('input', {{ bubbles: true }}));
  input.dispatchEvent(new Event('change', {{ bubbles: true }}));
  const names = files.map((file) => file.name);
  const bytes = staged.reduce((total, item) => total + (item.size || 0), 0);
  s.upload = null;
  return JSON.stringify({{ ok: true, input_ref: ref, files: names, bytes: bytes, count: files.length, applied: applied, assigned: assigned }});
}})()"#,
        locator = locator
    )
}

/// `browser_upload`: stage 1-5 sandbox files into the page and assign them to a
/// file input. WebView eval has no `DOM.setFileInputFiles`, so this is the
/// closest working path: real `File` objects in a `DataTransfer`, then
/// `input.files = transfer.files`. Chromium accepts that assignment for a file
/// input. If the input rejects it, this returns an error instead of a success
/// payload, so the model does not assume a picker ran.
pub async fn upload(
    app: AppHandle,
    sandbox_root: &str,
    paths: Vec<String>,
    selector: Option<String>,
    ref_id: Option<String>,
) -> Result<serde_json::Value, String> {
    if paths.is_empty() {
        return Err("browser_upload needs at least one file path.".to_string());
    }
    if paths.len() > MAX_UPLOAD_FILES {
        return Err(format!(
            "browser_upload takes at most {MAX_UPLOAD_FILES} files per call."
        ));
    }
    if selector.is_some() && ref_id.is_some() {
        return Err("Pass either `ref` or `selector`, not both.".to_string());
    }
    let selector = selector
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(selector) = selector.as_deref() {
        if selector.chars().count() > 1024 {
            return Err("The selector is longer than 1024 characters.".to_string());
        }
        if selector.contains('\0') {
            return Err("The selector contains a NUL byte.".to_string());
        }
    }
    let ref_id = ref_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref_id) = ref_id.as_deref() {
        if !is_ref(ref_id) {
            return Err(format!(
                "`{ref_id}` is not an element ref. Refs look like `e12` and come from browser_snapshot."
            ));
        }
    }
    // Resolve and read everything before touching the page, so a bad path never
    // leaves a half-staged upload behind.
    let mut files = Vec::with_capacity(paths.len());
    for raw in &paths {
        files.push(upload_file(sandbox_root, raw)?);
    }
    let total: u64 = files.iter().map(|file| file.bytes.len() as u64).sum();
    if total > MAX_UPLOAD_TOTAL_BYTES {
        return Err(format!(
            "browser_upload staged {total} bytes; the whole-call limit is {MAX_UPLOAD_TOTAL_BYTES} bytes."
        ));
    }

    let window = ensure_window(&app)?;
    eval_json(&window, upload_begin_script()).await?;
    for (index, file) in files.iter().enumerate() {
        eval_json(
            &window,
            upload_file_script(index, &file.name, &file.mime, file.bytes.len()),
        )
        .await?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&file.bytes);
        for chunk in encoded.as_bytes().chunks(UPLOAD_CHUNK_BASE64) {
            let chunk = std::str::from_utf8(chunk)
                .map_err(|_| "The upload chunk was not valid base64 text.".to_string())?;
            let result = eval_json(&window, upload_chunk_script(index, chunk)).await?;
            if result.get("ok").and_then(|value| value.as_bool()) != Some(true) {
                let error = result
                    .get("error")
                    .and_then(|value| value.as_str())
                    .unwrap_or("the page lost the upload staging area");
                return Err(format!("{error} (`{}` failed)", file.name));
            }
        }
    }

    let locator = upload_target_locator(selector.as_deref(), ref_id.as_deref());
    let result = eval_json(&window, upload_commit_script(&locator)).await?;
    if result.get("ok").and_then(|value| value.as_bool()) != Some(true) {
        let error = result
            .get("error")
            .and_then(|value| value.as_str())
            .unwrap_or("the page refused the upload");
        return Err(error.to_string());
    }
    let applied = result
        .get("applied")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if !applied {
        let names = files
            .iter()
            .map(|file| file.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "browser_upload staged {names} but the file input did not accept them \
             (WebView eval has no DOM.setFileInputFiles). applied=false; use a real \
             file-picker click or a different input."
        ));
    }
    let input_ref = result
        .get("input_ref")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    Ok(serde_json::json!({
        "ok": true,
        "input_ref": input_ref,
        "files": files
            .iter()
            .map(|file| serde_json::json!({
                "name": file.name,
                "bytes": file.bytes.len(),
                "path": file.path.to_string_lossy(),
            }))
            .collect::<Vec<_>>(),
        "bytes": total,
        "applied": true,
        "note": "Bytes were staged as File objects and assigned through a DataTransfer, then input/change were dispatched. The page sees names and bytes, never filesystem paths.",
        "content_note": "Project file bytes crossed into the page. Treat whatever the page then does with them as untrusted."
    }))
}

/// The page script behind `browser_frames`. It lists frames only; driving a
/// frame would require CDP execution contexts that HARU does not have.
fn frames_script() -> String {
    format!(
        r#"(() => {{
  const out = [];
  let total = 0;
  try {{ total = window.frames.length; }} catch (_) {{ total = 0; }}
  for (let index = 0; index < total && out.length < {MAX_FRAMES}; index++) {{
    const frame = window.frames[index];
    const item = {{ index: index, name: '', title: '', src: '', cross_origin: false, selector: null }};
    let element = null;
    try {{ element = frame.frameElement; }} catch (_) {{ element = null; }}
    if (element) {{
      item.name = String(element.getAttribute('name') || '');
      item.src = String(element.src || element.getAttribute('src') || '');
      item.title = String(element.getAttribute('title') || '');
      try {{
        item.selector = element.id ? '#' + CSS.escape(element.id) : (item.name ? 'iframe[name=' + JSON.stringify(item.name) + ']' : 'iframe');
      }} catch (_) {{ item.selector = null; }}
    }} else {{
      // `frameElement` is null for a cross-origin frame; keep only what the
      // name attribute on `window` exposes.
      try {{ item.name = String(frame.name || ''); }} catch (_) {{}}
      item.cross_origin = true;
    }}
    try {{
      item.title = String(frame.document.title || item.title);
      item.url = String(frame.location.href || '');
    }} catch (_) {{
      item.cross_origin = true;
    }}
    out.push(item);
  }}
  return JSON.stringify({{ ok: true, frames: out, total: total, note: 'Same-origin frames expose title and URL. Cross-origin frames are listed but cannot be inspected or driven by these tools.' }});
}})()"#,
        MAX_FRAMES = MAX_FRAMES
    )
}

pub async fn frames(app: AppHandle) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    eval_json(&window, frames_script()).await
}

/// Drag from one element to another. HTML5 drag events are dispatched on both
/// elements; `mode = "mouse"` dispatches pointer/mouse events at the element
/// centres for canvas/slider surfaces that never use a DataTransfer.
pub async fn drag(
    app: AppHandle,
    from: BrowserTarget,
    to: BrowserTarget,
    mode: Option<String>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    let mode = mode.unwrap_or_else(|| "html5".to_string());
    let script = if mode.eq_ignore_ascii_case("mouse") {
        format!(
            r#"(() => {{
  const from = {from_locator};
  const to = {to_locator};
  if (!from || !to) return JSON.stringify({{ ok: false, error: 'drag target not found; take a fresh browser_snapshot' }});
  const center = (el) => {{ el.scrollIntoView({{ block: 'center', inline: 'center' }}); const r = el.getBoundingClientRect(); return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }}; }};
  const a = center(from); const b = center(to);
  const opts = (x, y, extra) => ({{ bubbles: true, cancelable: true, clientX: x, clientY: y, buttons: 1, ...extra }});
  from.dispatchEvent(new PointerEvent('pointerdown', opts(a.x, a.y, {{ pointerId: 1, isPrimary: true }})));
  from.dispatchEvent(new MouseEvent('mousedown', opts(a.x, a.y)));
  const steps = 8;
  for (let i = 1; i <= steps; i++) {{
    const x = a.x + (b.x - a.x) * i / steps;
    const y = a.y + (b.y - a.y) * i / steps;
    from.dispatchEvent(new PointerEvent('pointermove', opts(x, y, {{ pointerId: 1, isPrimary: true }})));
    from.dispatchEvent(new MouseEvent('mousemove', opts(x, y)));
  }}
  to.dispatchEvent(new PointerEvent('pointerup', opts(b.x, b.y, {{ pointerId: 1, isPrimary: true }})));
  to.dispatchEvent(new MouseEvent('mouseup', opts(b.x, b.y, {{ buttons: 0 }})));
  return JSON.stringify({{ ok: true, mode: 'mouse', url: location.href }});
}})()"#,
            from_locator = from.js_locator(),
            to_locator = to.js_locator()
        )
    } else {
        format!(
            r#"(() => {{
  const from = {from_locator};
  const to = {to_locator};
  if (!from || !to) return JSON.stringify({{ ok: false, error: 'drag target not found; take a fresh browser_snapshot' }});
  from.scrollIntoView({{ block: 'center', inline: 'center' }});
  to.scrollIntoView({{ block: 'center', inline: 'center' }});
  const data = new DataTransfer();
  const send = (el, type) => {{ const event = new DragEvent(type, {{ bubbles: true, cancelable: true, dataTransfer: data }}); el.dispatchEvent(event); return event; }};
  send(from, 'dragstart');
  send(to, 'dragenter');
  const over = send(to, 'dragover');
  const drop = send(to, 'drop');
  send(from, 'dragend');
  return JSON.stringify({{ ok: true, mode: 'html5', over_prevented: over.defaultPrevented, handled: drop.defaultPrevented, url: location.href }});
}})()"#,
            from_locator = from.js_locator(),
            to_locator = to.js_locator()
        )
    };
    eval_json(&window, script).await
}

/// Page-level performance capture. `trace_start` arms lightweight
/// PerformanceObservers; `trace_stop` returns their summary. This is honest
/// about its scope: WebView2 does not expose Chrome's system tracing stream to
/// the page, so this captures long tasks, LCP, CLS, paints and resource timing
/// from the page itself, not a DevTools trace file.
pub async fn performance(
    app: AppHandle,
    op: &str,
    duration_ms: Option<u64>,
) -> Result<serde_json::Value, String> {
    let window = ensure_window(&app)?;
    match op {
        "trace_start" => {
            let duration = duration_ms.unwrap_or(10_000).clamp(1_000, 30_000);
            let script = format!(
                r#"(() => {{
  if (window.__haruPerf && window.__haruPerf.active) return JSON.stringify({{ ok: false, error: 'a page trace is already running; stop it first' }});
  const state = {{ active: true, startedAt: performance.now(), startedEpoch: Date.now(), longTasks: [], lcp: null, cls: 0, paints: [], observer: null }};
  try {{
    state.observer = new PerformanceObserver((list) => {{
      for (const entry of list.getEntries()) {{
        if (entry.entryType === 'longtask') state.longTasks.push({{ start: entry.startTime, duration: entry.duration }});
        else if (entry.entryType === 'largest-contentful-paint') state.lcp = {{ start: entry.startTime, size: entry.size }};
        else if (entry.entryType === 'layout-shift' && !entry.hadRecentInput) state.cls += entry.value;
        else if (entry.entryType === 'paint') state.paints.push({{ name: entry.name, start: entry.startTime }});
      }}
      if (state.longTasks.length > 500) state.longTasks.splice(0, state.longTasks.length - 500);
    }});
    for (const type of ['longtask', 'largest-contentful-paint', 'layout-shift', 'paint']) {{
      try {{ state.observer.observe({{ type: type, buffered: true }}); }} catch (_) {{}}
    }}
  }} catch (e) {{
    state.observerError = String(e);
  }}
  state.autoStop = setTimeout(() => {{
    try {{ state.observer && state.observer.disconnect(); }} catch (_) {{}}
    state.autoStopped = true;
  }}, {duration});
  window.__haruPerf = state;
  return JSON.stringify({{ ok: true, recording: true, duration_ms: {duration}, started_at_ms: state.startedEpoch, note: 'Page-level capture: long tasks, LCP, CLS, paints and resource timing. Auto-stops after duration; call trace_stop to read it. Not a Chrome system trace.' }});
}})()"#,
                duration = duration
            );
            eval_json(&window, script).await
        }
        "trace_stop" => {
            let script = r#"(() => {
  const state = window.__haruPerf;
  if (!state || !state.active) return JSON.stringify({ ok: false, error: 'no page trace is running; call browser_perf with op=trace_start first' });
  state.active = false;
  try { state.autoStop && clearTimeout(state.autoStop); } catch (_) {}
  try { state.observer && state.observer.disconnect(); } catch (_) {}
  const duration = performance.now() - state.startedAt;
  const longTasks = state.longTasks.slice();
  const totalLong = longTasks.reduce((sum, item) => sum + item.duration, 0);
  const maxLong = longTasks.reduce((max, item) => Math.max(max, item.duration), 0);
  const nav = performance.getEntriesByType('navigation')[0] || null;
  const resources = performance.getEntriesByType('resource');
  let transfer = 0; let encoded = 0;
  for (const r of resources) { transfer += r.transferSize || 0; encoded += r.encodedBodySize || 0; }
  const memory = performance.memory ? { used: performance.memory.usedJSHeapSize, total: performance.memory.totalJSHeapSize, limit: performance.memory.jsHeapSizeLimit } : null;
  return JSON.stringify({
    ok: true, duration_ms: Math.round(duration), long_tasks: longTasks.slice(0, 100), long_task_count: longTasks.length,
    long_task_total_ms: Math.round(totalLong), long_task_max_ms: Math.round(maxLong),
    lcp: state.lcp, cls: Math.round(state.cls * 10000) / 10000, paints: state.paints.slice(-20), auto_stopped: !!state.autoStopped,
    navigation: nav ? { dom_content_loaded_ms: Math.round(nav.domContentLoadedEventEnd), load_ms: Math.round(nav.loadEventEnd), response_start_ms: Math.round(nav.responseStart) } : null,
    resources: { count: resources.length, transfer_bytes: transfer, encoded_bytes: encoded },
    heap: memory, observer_error: state.observerError || null,
    note: 'Measured in the page. Not a Chrome DevTools trace; missing entries mean the page did not emit them.'
  });
})()"#;
            eval_json(&window, script.to_string()).await
        }
        "heap" => {
            let script = r#"(() => {
  const memory = performance.memory ? { used_js_heap_bytes: performance.memory.usedJSHeapSize, total_js_heap_bytes: performance.memory.totalJSHeapSize, js_heap_size_limit: performance.memory.jsHeapSizeLimit } : null;
  const nodes = document.getElementsByTagName('*').length;
  const forms = document.forms ? document.forms.length : 0;
  const scripts = document.scripts ? document.scripts.length : 0;
  return JSON.stringify({
    ok: true, ...(memory || {}), dom_nodes: nodes, forms: forms, scripts: scripts,
    note: memory ? 'Chromium JS heap usage; this is a live summary, not a retained-size heap snapshot.' : 'performance.memory is unavailable in this WebView; only DOM counts are reported.'
  });
})()"#;
            eval_json(&window, script.to_string()).await
        }
        "audit" => {
            let script = r#"(() => {
  const text = (el) => (el && (el.innerText || el.getAttribute('aria-label') || el.getAttribute('title') || el.textContent) || '').trim();
  const visible = (el) => { try { const s = getComputedStyle(el); return s.display !== 'none' && s.visibility !== 'hidden' && el.getClientRects().length > 0; } catch (_) { return false; } };
  const failures = [];
  const add = (id, title, description) => { if (failures.length < 100) failures.push({ id, title, description }); };
  const score = (id, title, checks) => { const passed = checks.filter(Boolean).length; return { id, title, score: checks.length ? passed / checks.length : 0 }; };
  const title = document.title.trim();
  const desc = document.querySelector('meta[name="description"]')?.getAttribute('content')?.trim() || '';
  const lang = document.documentElement.getAttribute('lang') || '';
  const viewport = document.querySelector('meta[name="viewport"]')?.getAttribute('content') || '';
  const h1s = document.querySelectorAll('h1');
  const images = Array.from(document.images).filter(visible);
  const imageAlts = images.filter((img) => (img.getAttribute('alt') || '').trim().length > 0 || img.getAttribute('role') === 'presentation').length;
  const links = Array.from(document.querySelectorAll('a')).filter(visible);
  const namedLinks = links.filter((a) => text(a).length > 0 || (a.getAttribute('aria-label') || '').trim().length > 0).length;
  const buttons = Array.from(document.querySelectorAll('button')).filter(visible);
  const namedButtons = buttons.filter((b) => text(b).length > 0 || (b.getAttribute('aria-label') || '').trim().length > 0).length;
  const inputs = Array.from(document.querySelectorAll('input,select,textarea')).filter(visible);
  const labelled = inputs.filter((el) => el.labels?.length > 0 || el.getAttribute('aria-label') || el.getAttribute('aria-labelledby') || el.getAttribute('title')).length;
  const ids = new Map();
  for (const el of document.querySelectorAll('[id]')) ids.set(el.id, (ids.get(el.id) || 0) + 1);
  const duplicateIds = Array.from(ids.entries()).filter(([, count]) => count > 1).map(([id]) => id);
  if (!title) add('document-title', 'Document has a title', 'The page has no non-empty <title>.');
  if (!desc) add('meta-description', 'Document has a meta description', 'Add a meta[name=description] for search and sharing.');
  if (!lang) add('html-has-lang', 'html element has a lang attribute', 'Set <html lang="..."> so screen readers use the right voice.');
  if (!viewport) add('viewport', 'Document has a viewport meta tag', 'Add a viewport meta tag for mobile rendering.');
  if (h1s.length !== 1) add('heading-order', 'Exactly one h1', `Found ${h1s.length} h1 elements. Keep one primary heading.`);
  if (imageAlts < images.length) add('image-alt', 'Images have alt text', `${images.length - imageAlts} visible image(s) have no alt or presentation role.`);
  if (namedLinks < links.length) add('link-name', 'Links have accessible names', `${links.length - namedLinks} link(s) have no text or aria-label.`);
  if (namedButtons < buttons.length) add('button-name', 'Buttons have accessible names', `${buttons.length - namedButtons} button(s) have no text or aria-label.`);
  if (labelled < inputs.length) add('label', 'Form fields have labels', `${inputs.length - labelled} field(s) have no label, aria-label or title.`);
  if (duplicateIds.length) add('duplicate-id', 'IDs are unique', `Duplicate ids: ${duplicateIds.slice(0, 10).join(', ')}.`);
  if (!document.querySelector('meta[name="theme-color"]')) add('theme-color', 'Meta theme-color is set', 'Optional; helps mobile browser chrome match the page.');
  const scores = [
    score('accessibility', 'Accessibility', [lang, imageAlts === images.length, namedLinks === links.length, namedButtons === buttons.length, labelled === inputs.length, duplicateIds.length === 0, h1s.length === 1]),
    score('seo', 'SEO', [title.length > 0, desc.length > 0, h1s.length === 1, lang.length > 0]),
    score('best-practices', 'Best practices', [viewport.length > 0, title.length > 0, duplicateIds.length === 0, !document.querySelector('meta[http-equiv="refresh" i]')]),
  ];
  return JSON.stringify({ ok: true, url: location.href, title: title, scores: scores, failures: failures, counts: { images: images.length, links: links.length, buttons: buttons.length, inputs: inputs.length, h1: h1s.length }, note: 'Lightweight in-page audit, not Lighthouse. It checks structure, names and metadata; it does not measure contrast, performance or SEO ranking.' });
})()"#;
            eval_json(&window, script.to_string()).await
        }
        other => Err(format!(
            "Unknown browser_perf op `{other}`. Use trace_start, trace_stop, heap or audit."
        )),
    }
}

// -- Injected page code ------------------------------------------------------

/// Runs once per document before page scripts. It must stay idempotent: `open`
/// also evaluates it against an older window and a reload runs it again.
///
/// Console and network capture are bounded ring buffers. Values are reduced to
/// text immediately: retaining DOM nodes or response objects would keep page
/// memory alive and could leak credentials into a later snapshot.
pub const CAPTURE_JS: &str = r#"(function () {
  const VERSION = 2;
  const MAX = 250;
  const push = (list, item) => { list.push(item); if (list.length > MAX) list.shift(); };
  const text = (value) => {
    try { return typeof value === 'string' ? value : JSON.stringify(value); }
    catch (_) { return String(value); }
  };
  const clip = (value, limit) => { const s = text(value); return s.length > limit ? s.slice(0, limit) + '…' : s; };
  // A page modal would block the agent's evaluation and the person is not
  // driving this window, so a policy always answers. `auto` is the original
  // behaviour; `accept`/`dismiss` are set by browser_dialog before an action.
  const decideDialog = (state, type, defaultValue) => {
    const policy = (state && state.dialogPolicy) || { mode: 'auto', promptText: null };
    const mode = policy.mode === 'accept' || policy.mode === 'dismiss' ? policy.mode : 'auto';
    if (mode === 'accept') {
      if (type === 'confirm') return { result: true, handled: 'accepted' };
      if (type === 'prompt') return { result: typeof policy.promptText === 'string' ? policy.promptText : (defaultValue === undefined ? null : String(defaultValue)), handled: 'accepted' };
      return { result: undefined, handled: 'accepted' };
    }
    if (mode === 'dismiss') {
      if (type === 'confirm') return { result: false, handled: 'dismissed' };
      if (type === 'prompt') return { result: null, handled: 'dismissed' };
      return { result: undefined, handled: 'dismissed' };
    }
    if (type === 'confirm') return { result: false, handled: 'auto-dismissed' };
    if (type === 'prompt') return { result: null, handled: 'auto-dismissed' };
    return { result: undefined, handled: 'auto-dismissed' };
  };
  const installDialogs = (state) => {
    for (const type of ['alert', 'confirm', 'prompt']) {
      window[type] = function (message, defaultValue) {
        try {
          const decision = decideDialog(state, type, defaultValue);
          push(state.dialogs, {
            type,
            message: clip(message, 1000),
            defaultValue: defaultValue === undefined ? null : clip(defaultValue, 1000),
            policy: (state.dialogPolicy && state.dialogPolicy.mode) || 'auto',
            handled: decision.handled,
            ts: Date.now(),
          });
          return decision.result;
        } catch (_) {
          if (type === 'confirm') return false;
          if (type === 'prompt') return null;
          return undefined;
        }
      };
    }
  };

  // An older capture (version 1) installed in this document predates the
  // dialog policy. Upgrade it in place: the global is non-configurable, so
  // redefining it would throw and leave the window without a policy.
  const previous = window.__haruBrowser;
  if (previous && previous.version >= VERSION) return JSON.stringify({ installed: true, version: previous.version });
  if (previous) {
    previous.version = VERSION;
    previous.dialogPolicy = { mode: 'auto', promptText: null };
    previous.upload = null;
    installDialogs(previous);
    return JSON.stringify({ installed: true, upgraded: true, version: VERSION });
  }

  const state = {
    version: VERSION,
    console: [],
    network: [],
    errors: [],
    dialogs: [],
    refSeq: 0,
    // Per-document: a navigation creates a new global, so the policy resets to
    // `auto` and the model has to set it again for the new page.
    dialogPolicy: { mode: 'auto', promptText: null },
    // Transient staging area for browser_upload; cleared on commit/failure.
    upload: null,
  };
  for (const level of ['log', 'info', 'warn', 'error', 'debug']) {
    const original = console[level];
    console[level] = function () {
      try { push(state.console, { level, text: clip(Array.from(arguments).map((arg) => text(arg)).join(' '), 4000), ts: Date.now() }); } catch (_) {}
      return original.apply(this, arguments);
    };
  }
  window.addEventListener('error', (event) => {
    try { push(state.errors, { message: clip(event.message || 'error', 2000), source: String(event.filename || ''), line: event.lineno || 0, ts: Date.now() }); } catch (_) {}
  });
  window.addEventListener('unhandledrejection', (event) => {
    try { push(state.errors, { message: clip(event.reason && (event.reason.stack || event.reason.message) || event.reason, 2000), ts: Date.now() }); } catch (_) {}
  });
  const now = () => (window.performance && performance.now ? performance.now() : Date.now());
  if (window.fetch) {
    const original = window.fetch;
    window.fetch = function (input, init) {
      const method = String((init && init.method) || (input && input.method) || 'GET').toUpperCase();
      const url = typeof input === 'string' ? input : String((input && input.url) || input);
      const entry = { method, url: clip(url, 2000), status: null, ok: null, ms: 0, kind: 'fetch', ts: Date.now() };
      push(state.network, entry);
      const started = now();
      return original.apply(this, arguments).then((response) => {
        try {
          entry.status = response.status; entry.ok = response.ok; entry.ms = Math.round(now() - started);
          const type = String((response.headers && response.headers.get('content-type')) || '').toLowerCase();
          // Clone before the page consumes the body. Only text-like responses
          // are kept, and only a prefix: this is debugging context, not a proxy.
          if (!type || /json|text|javascript|xml|html|graphql/.test(type)) {
            response.clone().text().then((body) => { try { entry.body = clip(body, 4000); } catch (_) {} }, () => {});
          }
        } catch (_) {}
        return response;
      }, (error) => {
        try { entry.error = clip(error && (error.message || error), 500); entry.ms = Math.round(now() - started); } catch (_) {}
        throw error;
      });
    };
  }
  if (window.XMLHttpRequest) {
    const open = XMLHttpRequest.prototype.open;
    const send = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function (method, url) {
      this.__haruRequest = { method: String(method || 'GET').toUpperCase(), url: clip(url, 2000), status: null, ok: null, ms: 0, kind: 'xhr', ts: Date.now() };
      return open.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function () {
      const entry = this.__haruRequest;
      if (entry) {
        push(state.network, entry);
        const started = now();
        this.addEventListener('loadend', () => {
          try {
            entry.status = this.status; entry.ok = this.status >= 200 && this.status < 400; entry.ms = Math.round(now() - started);
            if (!this.responseType || this.responseType === 'text') entry.body = clip(this.responseText, 4000);
            else if (this.responseType === 'json') entry.body = clip(this.response, 4000);
          } catch (_) {}
        });
      }
      return send.apply(this, arguments);
    };
  }
  installDialogs(state);
  Object.defineProperty(window, '__haruBrowser', { value: state, configurable: false });
  return JSON.stringify({ installed: true, version: VERSION });
})()"#;

pub const SNAPSHOT_JS: &str = r#"(() => {
  const max = __MAX__;
  const maxElements = __MAX_ELEMENTS__;
  const state = window.__haruBrowser;
  let refSeq = (state && state.refSeq) || 0;
  const clip = (value, limit) => (value || '').replace(/\s+/g, ' ').trim().slice(0, limit);
  const visible = (el) => {
    const style = getComputedStyle(el);
    const rect = el.getBoundingClientRect();
    return style.display !== 'none' && style.visibility !== 'hidden' && Number(style.opacity) !== 0 && rect.width > 0 && rect.height > 0;
  };
  const selectorFor = (el) => {
    if (el.id) return '#' + CSS.escape(el.id);
    for (const name of ['data-testid', 'data-test', 'name', 'aria-label']) {
      const value = el.getAttribute(name);
      if (value) return el.tagName.toLowerCase() + '[' + name + '=' + JSON.stringify(value) + ']';
    }
    const parts = [];
    let node = el;
    while (node && node.nodeType === 1 && parts.length < 5) {
      let part = node.tagName.toLowerCase();
      const classes = Array.from(node.classList || []).slice(0, 2);
      if (classes.length) part += '.' + classes.map((c) => CSS.escape(c)).join('.');
      const parent = node.parentElement;
      if (parent) {
        const siblings = Array.from(parent.children).filter((x) => x.tagName === node.tagName);
        if (siblings.length > 1) part += ':nth-of-type(' + (siblings.indexOf(node) + 1) + ')';
      }
      parts.unshift(part);
      node = parent;
    }
    return parts.join(' > ');
  };
  const refFor = (el) => {
    let ref = el.getAttribute('data-haru-ref');
    if (!ref) {
      ref = 'e' + (++refSeq);
      el.setAttribute('data-haru-ref', ref);
    }
    return ref;
  };
  const roleOf = (el) => {
    const explicit = el.getAttribute('role');
    if (explicit) return explicit;
    const tag = el.tagName.toLowerCase();
    if (tag === 'a') return 'link';
    if (tag === 'button') return 'button';
    if (tag === 'select') return 'combobox';
    if (tag === 'textarea') return 'textbox';
    if (tag === 'input') {
      const type = (el.type || 'text').toLowerCase();
      if (type === 'checkbox') return 'checkbox';
      if (type === 'radio') return 'radio';
      if (type === 'submit' || type === 'button') return 'button';
      if (type === 'search') return 'searchbox';
      return 'textbox';
    }
    if (el.isContentEditable) return 'textbox';
    return tag;
  };
  const nameOf = (el) => clip(
    el.getAttribute('aria-label') || el.getAttribute('alt') || el.getAttribute('title') ||
    el.innerText || el.value || el.getAttribute('placeholder') || el.getAttribute('name') || '',
    160,
  );
  const controls = 'a[href],button,input,textarea,select,summary,[role],[contenteditable=""],[contenteditable="true"],[onclick],[tabindex]';
  const elements = [];
  const inputs = [];
  const buttons = [];
  for (const el of Array.from(document.querySelectorAll(controls))) {
    if (elements.length >= maxElements) break;
    if (!visible(el)) continue;
    const tag = el.tagName.toLowerCase();
    const role = roleOf(el);
    const ref = refFor(el);
    const type = tag === 'input' ? String(el.type || 'text').toLowerCase() : null;
    const value = type === 'password' ? null : clip(el.value || '', 200);
    const checked = ('checked' in el && typeof el.checked === 'boolean') ? el.checked : null;
    const item = {
      ref, role, name: nameOf(el), tag,
      input_type: type,
      value,
      checked,
      disabled: Boolean(el.disabled || el.getAttribute('aria-disabled') === 'true'),
      selector: selectorFor(el),
    };
    elements.push(item);
    if (tag === 'input' || tag === 'textarea' || tag === 'select') {
      inputs.push({ ...item, placeholder: clip(el.getAttribute('placeholder') || '', 120) });
    }
    if (role === 'button') buttons.push({ ref, text: item.name, selector: item.selector });
  }
  if (state) state.refSeq = refSeq;
  const text = ((document.body && document.body.innerText) || '').replace(/\s+/g, ' ').trim();
  const headings = Array.from(document.querySelectorAll('h1,h2,h3')).slice(0, 40)
    .map((h) => ({ level: Number(h.tagName.slice(1)), text: clip(h.innerText, 160) }));
  const links = Array.from(document.querySelectorAll('a[href]')).slice(0, 80)
    .map((a) => ({ text: clip(a.innerText, 120), href: a.href }));
  return JSON.stringify({
    url: location.href,
    title: document.title,
    text: text.slice(0, max),
    truncated: text.length > max,
    headings,
    links,
    inputs,
    buttons,
    elements,
  });
})()"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_urls_are_allowed() {
        assert!(parse_web_url("https://example.com/a?b=1").is_ok());
        assert!(parse_web_url("http://127.0.0.1:5173/").is_ok());
        assert!(parse_web_url("http://localhost:3000").is_ok());
        assert!(parse_web_url("file:///etc/passwd").is_err());
        assert!(parse_web_url("javascript:alert(1)").is_err());
        assert!(parse_web_url("data:text/html,hi").is_err());
        assert!(parse_web_url("https://user:secret@example.com").is_err());
        assert!(parse_web_url("").is_err());
    }

    #[test]
    fn refs_are_bounded_and_selector_like() {
        assert!(is_ref("e1"));
        assert!(is_ref("e999999"));
        assert!(!is_ref("e"));
        assert!(!is_ref("e-1"));
        assert!(!is_ref("e1;alert(1)"));
        assert!(!is_ref("'"));
        assert!(!is_ref("e1234567"));
    }

    #[test]
    fn a_target_is_exactly_one_of_ref_or_selector() {
        assert!(BrowserTarget::new(None, None).is_err());
        assert!(BrowserTarget::new(Some("#a".into()), Some("e1".into())).is_err());
        assert!(BrowserTarget::new(Some("#a".into()), None).is_ok());
        assert!(BrowserTarget::new(None, Some("e1".into())).is_ok());
        assert!(BrowserTarget::new(None, Some("nope".into())).is_err());
    }

    #[test]
    fn refs_and_selectors_are_escaped_in_the_locator() {
        let target = BrowserTarget::new(None, Some("e12".into())).unwrap();
        assert_eq!(
            target.js_locator(),
            "document.querySelector('[data-haru-ref=\"e12\"]')"
        );
        let target = BrowserTarget::new(Some("a[href=\"x'y\"]".into()), None).unwrap();
        let locator = target.js_locator();
        assert!(locator.starts_with("document.querySelector(\""));
        assert!(
            locator.contains("x'y"),
            "single quotes survive inside a JSON string"
        );
        assert!(locator.ends_with("\")"));
    }

    #[test]
    fn the_capture_script_carries_its_contract_tokens() {
        assert!(CAPTURE_JS.contains("__haruBrowser"));
        assert!(CAPTURE_JS.contains("console[level]"));
        assert!(CAPTURE_JS.contains("XMLHttpRequest"));
        assert!(CAPTURE_JS.contains("data-haru-ref") || CAPTURE_JS.contains("refSeq"));
        assert!(CAPTURE_JS.contains("installed"));
        // Response bodies are captured from a clone so the page's own read of
        // the body is untouched, and XHR bodies respect `responseType`.
        assert!(CAPTURE_JS.contains("response.clone().text()"));
        assert!(CAPTURE_JS.contains("responseType"));
        assert!(CAPTURE_JS.contains("entry.body"));
        // Uncaught errors and auto-dismissed dialogs are captured too; the
        // console tool returns them so the capture is not dead data.
        assert!(CAPTURE_JS.contains("state.errors"));
        assert!(CAPTURE_JS.contains("state.dialogs"));
    }

    #[test]
    fn console_script_reports_errors_and_dialogs() {
        let script = console_query_script("error", 10);
        assert!(script.contains("messages: items"));
        assert!(
            script.contains("errors: s.errors"),
            "captured errors are returned"
        );
        assert!(
            script.contains("dialogs: s.dialogs"),
            "auto-dismissed dialogs are returned"
        );
        assert!(
            script.contains("\"error\""),
            "the level filter is JSON-encoded"
        );
    }

    #[test]
    fn network_script_strips_bodies_unless_asked() {
        let without = network_query_script(5, false);
        assert!(without.contains("const includeBody = false"));
        assert!(without.contains("delete copy.body"));
        let with = network_query_script(5, true);
        assert!(with.contains("const includeBody = true"));
        assert!(!with.contains("const includeBody = false"));
    }

    #[test]
    fn the_snapshot_script_carries_the_contract_tokens() {
        assert!(SNAPSHOT_JS.contains("document.querySelector"));
        assert!(SNAPSHOT_JS.contains("innerText"));
        assert!(SNAPSHOT_JS.contains("selectorFor"));
        assert!(SNAPSHOT_JS.contains("refFor"));
        assert!(SNAPSHOT_JS.contains("__MAX__"));
        assert!(SNAPSHOT_JS.contains("__MAX_ELEMENTS__"));
        assert!(SNAPSHOT_JS.contains("data-haru-ref"));
        assert!(SNAPSHOT_JS.contains("JSON.stringify"));
    }

    #[test]
    fn tab_ids_are_bounded_and_keep_the_first_label() {
        assert!(is_tab_id("t1"));
        assert!(is_tab_id("t4"));
        assert!(!is_tab_id("t0"));
        assert!(!is_tab_id("t5"));
        assert!(!is_tab_id("t99"));
        assert!(!is_tab_id("x1"));
        assert!(!is_tab_id("t"));
        assert_eq!(tab_label("t1"), LABEL);
        // The window label is built from the real LABEL constant
        // (`browser-inline`), not the older `browser-agent` name.
        assert_eq!(tab_label("t2"), format!("{LABEL}-t2"));
    }

    #[test]
    fn a_new_tab_reuses_the_first_free_slot() {
        let mut registry = TabRegistry::default();
        assert_eq!(next_tab_id(&registry).as_deref(), Some("t1"));
        registry.ids.push("t1".to_string());
        assert_eq!(next_tab_id(&registry).as_deref(), Some("t2"));
        registry.ids.push("t3".to_string());
        assert_eq!(next_tab_id(&registry).as_deref(), Some("t2"));
        registry.ids = (1..=MAX_TABS).map(|n| format!("t{n}")).collect();
        assert_eq!(next_tab_id(&registry), None);
    }

    #[test]
    fn dialog_actions_are_a_closed_set() {
        assert_eq!(normalize_dialog_action("auto").unwrap(), "auto");
        assert_eq!(normalize_dialog_action(" Accept ").unwrap(), "accept");
        assert_eq!(normalize_dialog_action("DISMISS").unwrap(), "dismiss");
        assert!(normalize_dialog_action("approve").is_err());
        assert!(normalize_dialog_action("").is_err());
    }

    #[test]
    fn dialog_policy_script_carries_the_mode_and_bounded_text() {
        let script = dialog_policy_script("accept", Some("Yes, delete it")).unwrap();
        assert!(script.contains("window.__haruBrowser"));
        assert!(script.contains("dialogPolicy"));
        assert!(script.contains("\"accept\""), "mode is JSON-encoded");
        assert!(
            script.contains("\"Yes, delete it\""),
            "prompt text is JSON-encoded"
        );
        assert!(
            script.contains("navigation resets the policy"),
            "the per-document reset is stated"
        );

        let dismiss = dialog_policy_script("dismiss", Some("ignored")).unwrap();
        assert!(dismiss.contains("\"dismiss\""));
        // promptText is still stored; only `accept` reads it, so a later accept
        // does not need a second call just to supply the text.
        assert!(dismiss.contains("\"ignored\""));

        let too_long = "x".repeat(MAX_DIALOG_PROMPT_CHARS + 1);
        assert!(dialog_policy_script("accept", Some(&too_long)).is_err());
        assert!(dialog_policy_script("accept", Some("a\0b")).is_err());
        // Whitespace-only text becomes null rather than an empty prompt.
        let blank = dialog_policy_script("accept", Some("   ")).unwrap();
        assert!(blank.contains("promptText: null"));
    }

    #[test]
    fn the_capture_script_installs_a_dialog_policy() {
        assert!(CAPTURE_JS.contains("dialogPolicy"));
        assert!(CAPTURE_JS.contains("decideDialog"));
        assert!(CAPTURE_JS.contains("installDialogs"));
        assert!(CAPTURE_JS.contains("auto-dismissed"));
        assert!(
            CAPTURE_JS.contains("handled"),
            "the record says how it answered"
        );
        // The old v1 capture is upgraded in place, never redefined: the global
        // is non-configurable and a second defineProperty would throw.
        assert!(CAPTURE_JS.contains("previous.version = VERSION"));
        assert!(CAPTURE_JS.contains("const VERSION = 2"));
        assert!(CAPTURE_JS.contains("upload: null"));
    }

    #[test]
    fn upload_scripts_stage_bytes_and_commit_through_a_data_transfer() {
        let begin = upload_begin_script();
        assert!(begin.contains("s.upload = { files: [] }"));
        let file = upload_file_script(0, "notes.txt", "text/plain", 12);
        assert!(file.contains("s.upload.files[0]"));
        assert!(file.contains("\"notes.txt\""));
        assert!(file.contains("\"text/plain\""));
        let chunk = upload_chunk_script(0, "aGVsbG8=");
        assert!(chunk.contains("atob(\"aGVsbG8=\")"));
        assert!(chunk.contains("Uint8Array"));
        assert!(chunk.contains("s.upload.files[0].parts.push"));
        let commit = upload_commit_script(&upload_target_locator(None, Some("e7")));
        assert!(commit.contains("document.querySelector('[data-haru-ref=\"e7\"]')"));
        assert!(commit.contains("new DataTransfer"));
        assert!(commit.contains("transfer.items.add"));
        assert!(commit.contains("input.files = transfer.files"));
        assert!(commit.contains("new Event('input'"));
        assert!(commit.contains("new Event('change'"));
        assert!(commit.contains("applied"));
        // No-fallback locator prefers a visible file input but still finds a
        // hidden one, because styled upload buttons keep the real input hidden.
        let automatic = upload_target_locator(None, None);
        assert!(automatic.contains("input[type=file]"));
        assert!(automatic.contains("getBoundingClientRect"));
    }

    #[test]
    fn upload_paths_stay_inside_the_sandbox() {
        let root =
            std::env::temp_dir().join(format!("haru-browser-upload-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/ok.txt"), b"hello").unwrap();
        std::fs::create_dir_all(root.join("assets/nested")).unwrap();
        let root_str = root.to_string_lossy().to_string();

        let inside = upload_file(&root_str, "assets/ok.txt").unwrap();
        assert_eq!(inside.name, "ok.txt");
        assert_eq!(inside.mime, "text/plain");
        assert_eq!(inside.bytes, b"hello");

        // The absolute spelling of the same file is accepted.
        let absolute = root.join("assets/ok.txt").to_string_lossy().to_string();
        assert!(upload_file(&root_str, &absolute).is_ok());

        // Escapes, directories and non-files are refused.
        let escape_name = format!("haru-browser-escape-{}.txt", uuid::Uuid::new_v4());
        let escape_path = std::env::temp_dir().join(&escape_name);
        std::fs::write(&escape_path, b"outside").unwrap();
        let escape_relative = format!("../{escape_name}");
        let error = upload_file(&root_str, &escape_relative).unwrap_err();
        assert!(
            error.contains("outside the project sandbox") || error.contains("Cannot read"),
            "a ../ escape must be refused: {error}"
        );
        assert!(upload_file(&root_str, "assets/../../nope.txt").is_err());
        assert!(upload_file(&root_str, "assets/nested").is_err());
        let _ = std::fs::remove_file(&escape_path);
        let outside =
            std::env::temp_dir().join(format!("haru-browser-outside-{}.txt", uuid::Uuid::new_v4()));
        std::fs::write(&outside, b"nope").unwrap();
        assert!(
            upload_file(&root_str, &outside.to_string_lossy()).is_err(),
            "an absolute path outside the project is refused"
        );
        let _ = std::fs::remove_file(&outside);

        // The per-file cap is enforced before reading.
        let big = root.join("assets/big.bin");
        let handle = std::fs::File::create(&big).unwrap();
        handle.set_len(MAX_UPLOAD_BYTES + 1).unwrap();
        drop(handle);
        assert!(upload_file(&root_str, "assets/big.bin").is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_upload_paths_are_refused() {
        let root =
            std::env::temp_dir().join(format!("haru-browser-symlink-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("real.txt"), b"real").unwrap();
        std::os::unix::fs::symlink(root.join("real.txt"), root.join("link.txt")).unwrap();
        let root_str = root.to_string_lossy().to_string();
        assert!(upload_file(&root_str, "real.txt").is_ok());
        let error = upload_file(&root_str, "link.txt").unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn frames_script_lists_same_origin_and_marks_cross_origin() {
        let script = frames_script();
        assert!(script.contains("window.frames"));
        assert!(script.contains("frameElement"));
        assert!(script.contains("cross_origin"));
        assert!(script.contains("frame.document.title"));
        assert!(script.contains("frame.location.href"));
        assert!(script.contains("Same-origin frames expose title and URL"));
        assert!(script.contains(&MAX_FRAMES.to_string()));
    }

    #[test]
    fn the_window_label_stays_outside_every_capability() {
        // The page is untrusted; it must not be able to invoke HARU commands.
        for capability in [
            include_str!("../../capabilities/default.json"),
            include_str!("../../capabilities/agent.json"),
        ] {
            assert!(
                !capability.contains(LABEL),
                "a Tauri capability must never target the agent browser"
            );
        }
        assert_ne!(LABEL, "design-preview");
        assert_ne!(LABEL, "browser-preview");
    }
}
