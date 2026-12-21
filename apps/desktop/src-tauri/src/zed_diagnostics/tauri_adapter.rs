use std::sync::{Arc, RwLock};
use tauri::{AppHandle, Emitter, Manager};

use super::types::{Diagnostic, DiagnosticGroup, DiagnosticSummary};

pub struct DiagnosticStore {
    pub diagnostics: Arc<RwLock<Vec<Diagnostic>>>,
}

impl DiagnosticStore {
    pub fn new() -> Self {
        Self {
            diagnostics: Arc::new(RwLock::new(Vec::new())),
        }
    }

    pub fn push(&self, file_path: &str, diagnostics: Vec<Diagnostic>) {
        let mut store = self.diagnostics.write().unwrap();
        store.retain(|d| d.file_path != file_path);
        store.extend(diagnostics);
    }

    pub fn clear(&self) {
        let mut store = self.diagnostics.write().unwrap();
        store.clear();
    }

    pub fn get_for_file(&self, file_path: &str) -> Vec<Diagnostic> {
        let store = self.diagnostics.read().unwrap();
        store
            .iter()
            .filter(|d| d.file_path == file_path)
            .cloned()
            .collect()
    }

    pub fn get_all(&self) -> Vec<Diagnostic> {
        let store = self.diagnostics.read().unwrap();
        store.clone()
    }

    pub fn get_summary(&self) -> DiagnosticSummary {
        let store = self.diagnostics.read().unwrap();
        DiagnosticSummary::compute(&store)
    }

    pub fn get_groups(&self) -> Vec<DiagnosticGroup> {
        let store = self.diagnostics.read().unwrap();
        super::types::group_by_file(&store)
    }
}

impl Default for DiagnosticStore {
    fn default() -> Self {
        Self::new()
    }
}

#[tauri::command]
pub async fn diagnostics_get_for_file(
    app: AppHandle,
    file_path: String,
) -> Result<Vec<Diagnostic>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<DiagnosticStore>();
        Ok(store.get_for_file(&file_path))
    })
    .await
    .map_err(|e| format!("diagnostics_get_for_file join failed: {}", e))?
}

#[tauri::command]
pub async fn diagnostics_get_summary(app: AppHandle) -> Result<DiagnosticSummary, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<DiagnosticStore>();
        Ok(store.get_summary())
    })
    .await
    .map_err(|e| format!("diagnostics_get_summary join failed: {}", e))?
}

#[tauri::command]
pub async fn diagnostics_clear(app: AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<DiagnosticStore>();
        store.clear();
        Ok(())
    })
    .await
    .map_err(|e| format!("diagnostics_clear join failed: {}", e))?
}

#[tauri::command]
pub async fn diagnostics_push(
    app: AppHandle,
    file_path: String,
    diagnostics: Vec<Diagnostic>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<DiagnosticStore>();
        store.push(&file_path, diagnostics);
        let summary = store.get_summary();
        let _ = app.emit("diagnostics-updated", summary);
        Ok(())
    })
    .await
    .map_err(|e| format!("diagnostics_push join failed: {}", e))?
}

#[tauri::command]
pub async fn diagnostics_get_all(app: AppHandle) -> Result<Vec<DiagnosticGroup>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let store = app.state::<DiagnosticStore>();
        Ok(store.get_groups())
    })
    .await
    .map_err(|e| format!("diagnostics_get_all join failed: {}", e))?
}
