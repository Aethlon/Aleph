//! WebView2 microphone permission for HARU's own webviews.
//!
//! wry 0.55 registers a `PermissionRequested` handler that only allows
//! clipboard reads; WebView2's default for every other kind is deny. Without
//! this shim `getUserMedia({ audio: true })` rejects with `NotAllowedError`
//! even when Windows lets the app use the microphone.
//!
//! The shim grants exactly one capability: microphone capture requested by a
//! document whose origin is the calling webview's own origin. Camera,
//! geolocation, notifications and third-party origins are left to WebView2.
//! The OS privacy toggle still applies on top, and HARU only calls this when
//! the user starts voice input.

#[tauri::command]
pub fn dictation_attach_permissions(window: tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(windows)]
    {
        let webview_url = window
            .url()
            .map_err(|error| format!("Could not read the webview origin: {error}"))?;
        let expected_origin = origin_of(&webview_url).ok_or_else(|| {
            "HARU cannot grant microphone access outside its own origin.".to_string()
        })?;

        let (tx, rx) = std::sync::mpsc::channel();
        window
            .with_webview(move |webview| {
                let _ = tx.send(attach_webview2(webview, expected_origin));
            })
            .map_err(|error| {
                format!("Could not attach the microphone permission handler: {error}")
            })?;
        match rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("The microphone permission handler did not attach in time.".to_string()),
        }
    }

    #[cfg(not(windows))]
    {
        // macOS grants media capture from wry's WKUIDelegate. Linux needs its
        // own WebKitGTK handler, which this build does not install.
        let _ = window;
        Ok(())
    }
}

fn origin_of(url: &url::Url) -> Option<String> {
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    let host = url.host_str()?;
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Some(format!("{}://{host}{port}", url.scheme()))
}

#[cfg(windows)]
fn attach_webview2(
    webview: tauri::webview::PlatformWebview,
    expected_origin: String,
) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        COREWEBVIEW2_PERMISSION_STATE_ALLOW,
    };
    use webview2_com::{take_pwstr, PermissionRequestedEventHandler};
    use windows::core::PWSTR;

    unsafe {
        let core = webview
            .controller()
            .CoreWebView2()
            .map_err(|error| format!("Could not open the WebView2 runtime: {error}"))?;
        let mut token = 0i64;
        core.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                if kind != COREWEBVIEW2_PERMISSION_KIND_MICROPHONE {
                    return Ok(());
                }

                let mut uri = PWSTR::null();
                if args.Uri(&mut uri).is_err() {
                    return Ok(());
                }
                let request_origin = url::Url::parse(&take_pwstr(uri))
                    .ok()
                    .and_then(|url| origin_of(&url));
                if request_origin.as_deref() != Some(expected_origin.as_str()) {
                    return Ok(());
                }

                // Setting a state is what suppresses WebView2's default prompt;
                // the v1 event args do not expose SetHandled.
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
                Ok(())
            })),
            &mut token,
        )
        .map_err(|error| format!("Could not attach the WebView2 microphone handler: {error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_is_scheme_host_and_port_only() {
        let url = url::Url::parse("http://tauri.localhost/agent?x=1").unwrap();
        assert_eq!(origin_of(&url).as_deref(), Some("http://tauri.localhost"));
        let dev = url::Url::parse("http://localhost:1420/").unwrap();
        assert_eq!(origin_of(&dev).as_deref(), Some("http://localhost:1420"));
        let other = url::Url::parse("https://example.com/").unwrap();
        assert_eq!(origin_of(&other).as_deref(), Some("https://example.com"));
        let file = url::Url::parse("file:///C:/tmp/a.html").unwrap();
        assert_eq!(origin_of(&file), None);
    }
}
