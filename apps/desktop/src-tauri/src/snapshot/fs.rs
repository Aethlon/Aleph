use std::fs;
use std::path::Path;
use uuid::Uuid;

/// Copies all modified tracked files into a timestamped backup directory
/// under `<backup_base>/<uuid>/`. The base lives in the OS appdata dir in
/// production (never under the project root).
///
/// Returns the backup directory path as the handle key.
pub fn backup_files(project_root: &str, backup_base: &Path, label: &str) -> Result<String, String> {
    let backup_id = Uuid::new_v4().to_string();
    let backup_dir = backup_base.join(&backup_id);

    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("Failed to create backup directory: {}", e))?;

    // Write a label file for identification.
    fs::write(backup_dir.join("_label.txt"), label)
        .map_err(|e| format!("Failed to write backup label: {}", e))?;

    // Walk the project root and copy source files.
    copy_dir_recursive(Path::new(project_root), &backup_dir, project_root)?;

    Ok(backup_dir.to_string_lossy().to_string())
}

/// Restores files from a backup directory back into the project root.
pub fn restore_backup(project_root: &str, backup_key: &str) -> Result<(), String> {
    let backup_dir = Path::new(backup_key);
    if !backup_dir.exists() {
        return Err(format!("Backup directory not found: {}", backup_key));
    }

    copy_dir_recursive(
        backup_dir,
        Path::new(project_root),
        &backup_dir.to_string_lossy(),
    )
}

/// Removes a backup directory entirely.
pub fn delete_backup(backup_key: &str) -> Result<(), String> {
    let backup_dir = Path::new(backup_key);
    if backup_dir.exists() {
        fs::remove_dir_all(backup_dir)
            .map_err(|e| format!("Failed to delete backup '{}': {}", backup_key, e))?;
    }
    Ok(())
}

// ── Private helpers ───────────────────────────────────────────────────────────

fn copy_dir_recursive(src: &Path, dst: &Path, _root: &str) -> Result<(), String> {
    for entry in fs::read_dir(src)
        .map_err(|e| format!("Cannot read directory '{}': {}", src.display(), e))?
    {
        let entry = entry.map_err(|e| format!("Failed to read directory entry: {}", e))?;
        let src_path = entry.path();
        let file_name = entry.file_name();
        let dst_path = dst.join(&file_name);

        // Skip hidden directories and common heavy dirs.
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') || name_str == "node_modules" || name_str == "target" {
            continue;
        }

        if src_path.is_dir() {
            fs::create_dir_all(&dst_path)
                .map_err(|e| format!("Failed to create dir '{}': {}", dst_path.display(), e))?;
            copy_dir_recursive(&src_path, &dst_path, _root)?;
        } else {
            fs::copy(&src_path, &dst_path).map_err(|e| {
                format!(
                    "Failed to copy '{}' -> '{}': {}",
                    src_path.display(),
                    dst_path.display(),
                    e
                )
            })?;
        }
    }
    Ok(())
}
