use std::path::PathBuf;

pub fn get_memory_db_path(app_handle: &tauri::AppHandle, dir: &str) -> Result<PathBuf, String> {
    crate::db::get_db_path(app_handle, dir)
}

pub fn get_memory_db_connection(
    app_handle: &tauri::AppHandle,
    dir: &str,
) -> Result<crate::db::DbPooledConn, String> {
    crate::db::get_db_connection(app_handle, dir)
}
