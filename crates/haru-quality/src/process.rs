//! Process spawning that never flashes a console window on Windows.
//!
//! The desktop app is a GUI (windows-subsystem) process and spawns console
//! binaries; without `CREATE_NO_WINDOW` Windows allocates a console for the
//! child. This is the crate-local equivalent of `apps/desktop/src-tauri/src/proc.rs`:
//! `haru-quality` must not depend on the app, so it carries the one helper it
//! needs. A test keeps raw `Command::new` out of the rest of the crate.

use std::process::Command;

/// `CREATE_NO_WINDOW`.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A `Command` that will not open a console window on Windows.
pub fn hidden_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// The same drift guard the app has: a raw constructor outside this helper
    /// will pop a console on Windows.
    #[test]
    fn no_bare_command_new_outside_helper() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src, &mut files);
        assert!(!files.is_empty(), "no .rs files under {}", src.display());

        let this = src.join("process.rs");
        let mut violations = Vec::new();
        for file in files {
            if file == this {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            for (index, line) in text.lines().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                if line.contains("Command::new(") && !line.contains("hidden_command") {
                    violations.push(format!("{}:{}: {}", file.display(), index + 1, trimmed));
                }
            }
        }
        assert!(
            violations.is_empty(),
            "raw `Command::new(` will flash a console on Windows; use `process::hidden_command`:\n{}",
            violations.join("\n")
        );
    }
}
