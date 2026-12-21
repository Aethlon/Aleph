use crate::proc::hidden_cmd;

/// Saves the current working tree state as a Git stash.
///
/// Returns the stash reference string (e.g. `"stash@{0}"`) on success.
pub fn stash_save(project_root: &str, label: &str) -> Result<String, String> {
    let msg = format!("haru-snapshot: {}", label);

    let output = hidden_cmd("git")
        .args(["stash", "push", "--include-untracked", "-m", &msg])
        .current_dir(project_root)
        .output()
        .map_err(|e| format!("git stash push failed: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        return Err(format!("git stash push error: {}", stderr));
    }

    // Retrieve the ref of the stash we just created.
    let ref_output = hidden_cmd("git")
        .args(["stash", "list", "--format=%gd", "-1"])
        .current_dir(project_root)
        .output()
        .map_err(|e| format!("git stash list failed: {}", e))?;

    let stash_ref = String::from_utf8_lossy(&ref_output.stdout)
        .trim()
        .to_string();

    if stash_ref.is_empty() {
        Err("Could not determine stash reference after git stash push".to_string())
    } else {
        Ok(stash_ref)
    }
}

/// Applies and removes a stash by reference, restoring the working tree.
pub fn stash_pop(project_root: &str, stash_ref: &str) -> Result<(), String> {
    let output = hidden_cmd("git")
        .args(["stash", "pop", stash_ref])
        .current_dir(project_root)
        .output()
        .map_err(|e| format!("git stash pop failed: {}", e))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        Err(format!("git stash pop error: {}", stderr))
    }
}

/// Drops a stash by reference without applying it (used after successful validation).
pub fn stash_drop(project_root: &str, stash_ref: &str) -> Result<(), String> {
    let output = hidden_cmd("git")
        .args(["stash", "drop", stash_ref])
        .current_dir(project_root)
        .output()
        .map_err(|e| format!("git stash drop failed: {}", e))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        Err(format!("git stash drop error: {}", stderr))
    }
}
