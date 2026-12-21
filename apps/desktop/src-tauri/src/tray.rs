//! System tray + close-to-background behaviour.
//!
//! Closing the primary Aleph window hides it to the tray instead of exiting
//! the app, so the loopback daemon (port 4318), the Aethlon relay connector,
//! the remote console and any running agents keep working in the background
//! while the window is closed. `haru` CLI and the paired-device console stay
//! reachable. "Quit Aleph" in the tray menu (or an updater relaunch) really
//! exits.

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

static EXITING: AtomicBool = AtomicBool::new(false);

/// True once the user chose Quit: window close requests must then go through.
pub fn is_exiting() -> bool {
    EXITING.load(Ordering::Acquire)
}

/// Let the next close request exit the app (tray "Quit").
pub fn allow_exit() {
    EXITING.store(true, Ordering::Release);
}

/// The primary ADE window is `agent`; the full build's IDE window is `main`.
/// The Crew window is a secondary tool window and closes normally.
fn hides_to_tray(label: &str) -> bool {
    matches!(label, "agent" | "main")
}

/// Should this close request become "hide to tray" instead of exiting?
pub fn should_hide(window_label: &str) -> bool {
    !is_exiting() && hides_to_tray(window_label)
}

/// Bring Aleph back from the tray: show, un-minimise and focus the window.
pub fn show_window(app: &AppHandle) {
    let window = app
        .get_webview_window("agent")
        .or_else(|| app.get_webview_window("main"));
    if let Some(window) = window {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Build the tray icon. Called once from `setup`.
pub fn init(app: &AppHandle) {
    let show = match MenuItem::with_id(app, "show", "Open Aleph", true, None::<&str>) {
        Ok(item) => item,
        Err(error) => {
            tracing::warn!("tray: could not build menu items: {error}");
            return;
        }
    };
    let quit = match MenuItem::with_id(app, "quit", "Quit Aleph", true, None::<&str>) {
        Ok(item) => item,
        Err(error) => {
            tracing::warn!("tray: could not build menu items: {error}");
            return;
        }
    };
    let menu = match PredefinedMenuItem::separator(app) {
        Ok(separator) => Menu::with_items(app, &[&show, &separator, &quit]),
        Err(_) => Menu::with_items(app, &[&show, &quit]),
    };
    let menu = match menu {
        Ok(menu) => menu,
        Err(error) => {
            tracing::warn!("tray: could not build menu: {error}");
            return;
        }
    };
    let mut builder = TrayIconBuilder::with_id("aleph-tray")
        .tooltip("Aleph — running in the background")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_window(app),
            "quit" => {
                allow_exit();
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    match builder.build(app) {
        Ok(_) => {
            tracing::info!("tray icon ready (closing the window hides Aleph to the background)")
        }
        Err(error) => tracing::warn!("tray: could not create tray icon: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_windows_hide_to_tray_and_crew_does_not() {
        assert!(hides_to_tray("agent"));
        assert!(hides_to_tray("main"));
        assert!(!hides_to_tray("crew"));
        // Once exiting, nothing hides.
        allow_exit();
        assert!(!should_hide("agent"));
    }
}
