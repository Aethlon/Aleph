//! Process spawning that never flashes a console window on Windows.
//!
//! A packaged HARU build is a GUI (windows-subsystem) process. When it spawns a
//! console-subsystem binary - gopls, `where.exe`, git, cargo, npx, rg,
//! powershell - Windows allocates a console for the child and shows it. The
//! flag is not inherited from the parent, and `.output()`/`.status()` pop a
//! window just like `.spawn()` does, so a one-shot probe flashes too.
//!
//! This has to be a helper rather than a per-site `#[cfg(windows)] { ... }`
//! incantation because the incantation rots silently: there are ~54 spawn sites
//! and ~33 of them had drifted without it, which is how the packaged exe ended
//! up showing two console windows on launch (`lsp/mod.rs` gopls, `lsp/registry.rs`
//! `where.exe`). One constructor means one place knows about the flag, and
//! `mod tests` can assert no raw `Command::new` ever comes back.

use std::ffi::OsStr;
use std::process::Command;

/// `CREATE_NO_WINDOW`. Windows-only in effect; on other platforms the flag is
/// never passed (see `hidden_cmd`).
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A `Command` that will not open a console window on Windows.
///
/// Drop-in replacement for `std::process::Command::new`. `CommandExt::
/// creation_flags` is `#[cfg(windows)]`-only, so the cfg lives inside here —
/// callers stay platform-agnostic and cannot forget the `use`.
pub fn hidden_cmd(program: &str) -> Command {
    hidden_cmd_os(OsStr::new(program))
}

/// Same as [`hidden_cmd`], for programs that are already `OsStr`/path-shaped.
pub fn hidden_cmd_os(program: &OsStr) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Pick the shell an agent command was written for.
///
/// Windows has two incompatible dialects and the model naturally writes both.
/// Forcing everything through PowerShell 5.1 made valid CMD commands fail
/// (`cd /d ...`, `&&`, `timeout /t`, `%APPDATA%`) and produced an empty
/// background log because the script never ran. Use CMD for ordinary shell
/// work and switch to PowerShell only when the command actually names a
/// PowerShell cmdlet or variable.
#[cfg(windows)]
pub fn shell_command(command: &str) -> Command {
    let lower = command.to_ascii_lowercase();
    let powershell = [
        "powershell",
        "pwsh",
        "get-",
        "set-",
        "new-item",
        "remove-item",
        "copy-item",
        "move-item",
        "select-object",
        "where-object",
        "foreach-object",
        "write-output",
        "write-error",
        "start-process",
        "stop-process",
        "$env:",
        "-recurse",
        "-literalpath",
        "-erroraction",
    ]
    .iter()
    .any(|marker| lower.contains(marker));

    let cmd = if powershell {
        use base64::Engine;
        let utf16: Vec<u8> = command
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
        let mut cmd = hidden_cmd("powershell.exe");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ]);
        cmd
    } else {
        use std::os::windows::process::CommandExt;
        // `/D /S /C` strips only the outer quote pair without Rust escaping
        // inner `"` into `\"` (which cmd.exe does not understand).
        let mut cmd = hidden_cmd("cmd.exe");
        cmd.args(["/D", "/S", "/C"]);
        let single_line = command.replace("\r\n", " && ").replace('\n', " && ");
        cmd.raw_arg(format!("\"{}\"", single_line));
        cmd
    };
    cmd
}

/// POSIX commands are already a single dialect; keep `/bin/sh`.
#[cfg(not(windows))]
pub fn shell_command(command: &str) -> Command {
    let mut cmd = hidden_cmd("/bin/sh");
    cmd.args(["-c", command]);
    cmd
}

/// Add the toolchain directories a GUI launch usually misses to `PATH`.
///
/// A packaged app launched from Explorer/Start Menu is not a login shell: on
/// Windows `%APPDATA%\npm` and `%USERPROFILE%\.cargo\bin` are only present if
/// the user already added them, and on macOS/Linux a Dock/Finder launch
/// inherits a minimal PATH. Language servers are exactly the kind of tool users
/// install into those directories, so a `which` miss there is not "not
/// installed" — it is "the app cannot see what the user installed".
///
/// Best effort by design: a directory that does not exist is skipped, and a
/// non-UTF-8 PATH is left untouched rather than guessed at.
pub fn ensure_toolchain_paths() {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()
        .map(std::path::PathBuf::from);

    if let Some(home) = &home {
        for rel in [
            ".cargo/bin",
            ".local/bin",
            ".bun/bin",
            ".deno/bin",
            ".dotnet/tools",
            "go/bin",
            ".volta/bin",
            ".npm-global/bin",
        ] {
            candidates.push(home.join(rel));
        }
    }

    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            candidates.push(std::path::PathBuf::from(appdata).join("npm"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(std::path::PathBuf::from(&local).join("pnpm"));
            candidates.push(
                std::path::PathBuf::from(&local)
                    .join("Programs")
                    .join("LLVM")
                    .join("bin"),
            );
        }
        if let Ok(program_files) = std::env::var("ProgramFiles") {
            candidates.push(
                std::path::PathBuf::from(&program_files)
                    .join("LLVM")
                    .join("bin"),
            );
            candidates.push(std::path::PathBuf::from(&program_files).join("nodejs"));
        }
        if let Ok(program_data) = std::env::var("ProgramData") {
            candidates.push(
                std::path::PathBuf::from(program_data)
                    .join("chocolatey")
                    .join("bin"),
            );
        }
        if let Ok(userprofile) = std::env::var("USERPROFILE") {
            candidates.push(
                std::path::PathBuf::from(userprofile)
                    .join("scoop")
                    .join("shims"),
            );
        }
        if let Ok(java_home) = std::env::var("JAVA_HOME") {
            candidates.push(std::path::PathBuf::from(java_home).join("bin"));
        }
    }

    #[cfg(not(windows))]
    {
        for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            candidates.push(std::path::PathBuf::from(dir));
        }
    }

    let Ok(current) = std::env::var("PATH") else {
        return;
    };
    let mut seen: Vec<String> = current
        .split(if cfg!(windows) { ';' } else { ':' })
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect();
    let mut extras: Vec<String> = Vec::new();
    for dir in candidates {
        if !dir.is_dir() {
            continue;
        }
        let text = dir.to_string_lossy().into_owned();
        let key = text.to_ascii_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        extras.push(text);
    }
    if extras.is_empty() {
        return;
    }
    let separator = if cfg!(windows) { ';' } else { ':' };
    let joined = format!(
        "{}{}{}",
        extras.join(&separator.to_string()),
        separator,
        current
    );
    // `set_var` is the only way to make an already-created `Command` inherit
    // the augmented PATH; every LSP spawn goes through `Command`, not a shell.
    std::env::set_var("PATH", joined);
}

#[cfg(test)]
mod tests {
    use super::shell_command;
    use std::fs;
    use std::path::{Path, PathBuf};

    const FOREIGN_OWNED: &[&str] = &[];

    #[test]
    fn shell_dialect_matches_the_command() {
        #[cfg(windows)]
        {
            let cmd = shell_command("cd /d C:\\work && npm run dev");
            assert!(cmd
                .get_program()
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("cmd.exe"));
            let ps = shell_command("Get-ChildItem -Recurse; $env:PATH");
            assert!(ps
                .get_program()
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("powershell"));
            let rm = shell_command("Remove-Item -Recurse -Force .\\build");
            assert!(rm
                .get_program()
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("powershell"));
        }
        #[cfg(not(windows))]
        {
            let cmd = shell_command("cd /tmp && npm run dev");
            assert!(cmd.get_program().to_string_lossy().contains("sh"));
        }
    }

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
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

    /// Guards against the drift that produced the launch-time console flashes:
    /// any raw `Command::new(` outside this module is a site that will pop a
    /// console on Windows unless it sets the flag by hand.
    #[test]
    fn no_bare_command_new_outside_helper() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src, &mut files);
        assert!(
            !files.is_empty(),
            "no .rs files found under {}",
            src.display()
        );

        let this = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("proc.rs");
        let mut violations = Vec::new();
        for file in files {
            if file == this {
                continue;
            }
            let rel = file.strip_prefix(&src).unwrap_or(&file);
            if FOREIGN_OWNED.iter().any(|owned| rel.starts_with(owned)) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            for (idx, line) in text.lines().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") || trimmed.starts_with("///") {
                    continue;
                }
                if line.contains("Command::new(") && !line.contains("hidden_cmd") {
                    violations.push(format!("{}:{}: {}", rel.display(), idx + 1, trimmed));
                }
            }
        }

        assert!(
            violations.is_empty(),
            "raw `Command::new(` will flash a console window on Windows; \
             use `crate::proc::hidden_cmd` / `hidden_cmd_os`:\n{}",
            violations.join("\n"),
        );
    }
}
