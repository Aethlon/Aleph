use super::TerminalManager;
use tauri::{Emitter, Manager};

/// Create a PTY.
///
/// `id` is client-generated: the frontend registers its output listeners for
/// `terminal:output:{id}` BEFORE invoking this command, so the shell's first
/// bytes (including the prompt) can never be emitted into the void. An omitted
/// id falls back to a backend UUID for older callers and tests.
#[tauri::command]
pub async fn terminal_create(
    app: tauri::AppHandle,
    id: Option<String>,
    shell: Option<String>,
    cwd: Option<String>,
    env: Option<Vec<String>>,
    rows: u16,
    cols: u16,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // User-PTY cap: register a slot before spawning; roll it back if the
        // spawn itself fails so failed creates never leak quota.
        crate::resource_limiter::register_user_pty()?;
        let manager = app.state::<TerminalManager>();
        let result = manager.create_with_env(
            id,
            shell,
            cwd,
            env.unwrap_or_default(),
            rows,
            cols,
            {
                let app_handle = app.clone();
                move |session_id: &str, data: &[u8]| {
                    let event_name = format!("terminal:output:{}", session_id);
                    let encoded = data_to_event_payload(data);
                    let _ = app_handle.emit(&event_name, encoded);
                }
            },
            {
                let app_handle = app.clone();
                move |session_id: &str, cwd: &str| {
                    // Canonicalize (and drop the \\?\ verbatim prefix Windows
                    // adds) so the frontend's project-root filter matches.
                    let resolved = match std::fs::canonicalize(cwd) {
                        Ok(path) => crate::shell::strip_unc_prefix(path)
                            .to_string_lossy()
                            .into_owned(),
                        Err(_) => cwd.to_string(),
                    };
                    let _ = app_handle.emit(&format!("pty-cwd-{}", session_id), resolved);
                }
            },
        );
        match result {
            Ok(id) => Ok(id),
            Err(e) => {
                crate::resource_limiter::unregister_user_pty();
                Err(e)
            }
        }
    })
    .await
    .map_err(|e| format!("terminal_create join failed: {}", e))?
}

#[tauri::command]
pub async fn terminal_write(app: tauri::AppHandle, id: String, data: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app.state::<TerminalManager>();
        manager.write(&id, data.as_bytes())
    })
    .await
    .map_err(|e| format!("terminal_write join failed: {}", e))?
}

#[tauri::command]
pub async fn terminal_resize(
    app: tauri::AppHandle,
    id: String,
    rows: u16,
    cols: u16,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app.state::<TerminalManager>();
        manager.resize(&id, rows, cols)
    })
    .await
    .map_err(|e| format!("terminal_resize join failed: {}", e))?
}

#[tauri::command]
pub async fn terminal_kill(app: tauri::AppHandle, id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app.state::<TerminalManager>();
        let result = manager.kill(&id);
        // Only a successful removal held a user-PTY slot - release it.
        if result.is_ok() {
            crate::resource_limiter::unregister_user_pty();
        }
        result
    })
    .await
    .map_err(|e| format!("terminal_kill join failed: {}", e))?
}

#[tauri::command]
pub async fn terminal_get_lines(
    app: tauri::AppHandle,
    id: String,
    from: usize,
    count: usize,
) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app.state::<TerminalManager>();
        manager.get_lines(&id, from, count)
    })
    .await
    .map_err(|e| format!("terminal_get_lines join failed: {}", e))?
}

#[tauri::command]
pub async fn terminal_search(
    app: tauri::AppHandle,
    id: String,
    query: String,
) -> Result<Vec<usize>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app.state::<TerminalManager>();
        manager.search(&id, &query)
    })
    .await
    .map_err(|e| format!("terminal_search join failed: {}", e))?
}

#[tauri::command]
pub async fn terminal_list(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let manager = app.state::<TerminalManager>();
        Ok(manager.list_sessions())
    })
    .await
    .map_err(|e| format!("terminal_list join failed: {}", e))?
}

pub fn data_to_event_payload(data: &[u8]) -> String {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    STANDARD.encode(data)
}
