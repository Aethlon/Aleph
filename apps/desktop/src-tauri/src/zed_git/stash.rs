use crate::zed_git::types::StashEntry;

pub fn stash_list(dir: &str) -> Result<Vec<StashEntry>, String> {
    // Run stash list with default format to get index + message
    let output = crate::zed_git::git_command(dir)
        .args(["stash", "list"])
        .output()
        .map_err(|e| format!("Failed to run git stash list: {}", e))?;

    if !output.status.success() {
        return Ok(Vec::new());
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let mut entries = Vec::new();

    // Also try to get timestamps via rev-parse on each stash ref
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // Parse: "stash@{N}: On branch: message" or "stash@{N}: WIP on branch: message"
        if let Some(rest) = line.strip_prefix("stash@{") {
            if let Some(end) = rest.find('}') {
                let idx: usize = rest[..end].parse().unwrap_or(0);
                let msg_part = rest[end + 2..].trim().to_string(); // skip ": "

                let timestamp = get_stash_timestamp(dir, idx);
                let (branch, message) = parse_stash_message(&msg_part);

                entries.push(StashEntry {
                    index: idx,
                    message,
                    branch,
                    timestamp,
                });
            }
        }
    }

    Ok(entries)
}

fn get_stash_timestamp(dir: &str, index: usize) -> i64 {
    let ref_str = format!("stash@{{{}}}", index);
    let output = crate::zed_git::git_command(dir)
        .args(["log", "-1", "--format=%ct", &ref_str])
        .output()
        .ok();
    if let Some(out) = output {
        if out.status.success() {
            let ts = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if let Ok(t) = ts.parse::<i64>() {
                return t;
            }
        }
    }
    0
}

pub fn stash_save(dir: &str, message: &str) -> Result<(), String> {
    let mut args = vec!["stash", "push"];
    if !message.is_empty() {
        args.push("-m");
        args.push(message);
    }
    let output = crate::zed_git::git_command(dir)
        .args(&args)
        .output()
        .map_err(|e| format!("Failed to run git stash save: {}", e))?;

    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

pub fn stash_apply(dir: &str, index: usize) -> Result<(), String> {
    let ref_str = format!("stash@{{{}}}", index);
    let output = crate::zed_git::git_command(dir)
        .args(["stash", "apply", &ref_str])
        .output()
        .map_err(|e| format!("Failed to run git stash apply: {}", e))?;

    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

pub fn stash_drop(dir: &str, index: usize) -> Result<(), String> {
    let ref_str = format!("stash@{{{}}}", index);
    let output = crate::zed_git::git_command(dir)
        .args(["stash", "drop", &ref_str])
        .output()
        .map_err(|e| format!("Failed to run git stash drop: {}", e))?;

    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn parse_stash_message(input: &str) -> (Option<String>, String) {
    if let Some(stripped) = input.strip_prefix("WIP on ") {
        if let Some(colon_pos) = stripped.find(": ") {
            let branch = stripped[..colon_pos].to_string();
            let message = stripped[colon_pos + 2..].to_string();
            if !branch.is_empty() && !message.is_empty() {
                return (Some(branch), message);
            }
        }
    }

    if let Some(stripped) = input.strip_prefix("On ") {
        if let Some(colon_pos) = stripped.find(": ") {
            let branch = stripped[..colon_pos].to_string();
            let message = stripped[colon_pos + 2..].to_string();
            if !branch.is_empty() && !message.is_empty() {
                return (Some(branch), message);
            }
        }
    }

    (None, input.to_string())
}
