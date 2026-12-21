// Shell integration installer - OSC 133 prompt marks for the user's shell.
//
// The `zed_terminal` PTY path spawns the shell bare, so the terminal only sees
// OSC 7 if the user's own profile emits it, and never sees exit codes. The
// repository's PowerShell init script (`sessions/ps_init/prompt.ps1`) already
// emits `OSC 133;D;<code>` before each prompt, but that script is only loaded
// on the older `create_session` path.
//
// This module writes a small, idempotent instrumentation snippet into a LIVE
// shell through the PTY it already owns:
//
//   * it is written to the PTY as input, so the shell - not the app - interprets
//     it; nothing is spawned and `portable_pty` is untouched
//   * each session is instrumented at most once, tracked by PTY id, so a
//     remount or a retry cannot stack duplicate prompt wrappers
//   * a shell we do not recognise is left completely alone
//
// Installing is best effort by design: the frontend parses OSC 133 straight out
// of the PTY byte stream (`features/terminal/shellIntegration.ts`), so a shell
// that already emits marks (oh-my-posh, p10k, starship) works whether or not
// this command ever runs.

use lazy_static::lazy_static;
use parking_lot::Mutex;
use std::collections::HashSet;
use tauri::Manager;

lazy_static! {
    /// PTY ids we have already written instrumentation into. A shell that was
    /// never instrumented is simply absent, which is not an error.
    static ref INSTRUMENTED: Mutex<HashSet<String>> = Mutex::new(HashSet::new());
}

/// PowerShell/pwsh: wrap whatever `prompt` is currently defined so every prompt
/// is preceded by a mark and followed by an exit-code mark. Falls back to
/// defining a prompt when the shell has none.
const POWERSHELL_SNIPPET: &str = r#"
$global:__haruBasePrompt = $function:prompt
function global:prompt {
  $c = if ($null -eq $LASTEXITCODE) { 0 } else { $LASTEXITCODE }
  $e = [char]27
  [Console]::Out.Write("$e]133;A$([char]7)")
  if ($global:__haruBasePrompt) { & $global:__haruBasePrompt } else { "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) " }
  [Console]::Out.Write("$e]133;D;$c$([char]7)")
}
$global:__haruBasePrompt = $null
"#;

/// bash: `PROMPT_COMMAND` runs immediately before each prompt, so a `D` mark
/// with the previous status followed by an `A` mark is exactly the OSC 133
/// contract. The existing value is preserved.
const BASH_SNIPPET: &str = r#"__haru_pc="$PROMPT_COMMAND"; __haru_pc() { printf '\033]133;D;%s\007' "$?"; printf '\033]133;A\007'; }; PROMPT_COMMAND="__haru_pc${__haru_pc:+;$__haru_pc}""#;

/// zsh: same idea via the `precmd` hook.
const ZSH_SNIPPET: &str = r#"
__haru_precmd() { printf '\033]133;D;%s\007' "$?"; printf '\033]133;A\007'; }
autoload -Uz add-zsh-hook 2>/dev/null && add-zsh-hook precmd __haru_precmd
"#;

/// The snippet for a shell, or None when we have nothing safe to inject.
pub fn integration_snippet(shell: &str) -> Option<&'static str> {
    let name = shell
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase();
    if name.contains("powershell") || name.contains("pwsh") {
        Some(POWERSHELL_SNIPPET)
    } else if name.contains("zsh") {
        Some(ZSH_SNIPPET)
    } else if name.contains("bash") {
        Some(BASH_SNIPPET)
    } else {
        None
    }
}

/// The bytes to write into the PTY: the snippet, then a newline so the shell
/// runs it as one command.
pub fn integration_input(shell: &str) -> Option<String> {
    integration_snippet(shell).map(|snippet| format!("{snippet}\r"))
}

/// Test seam: has this PTY already been instrumented?
pub fn is_instrumented(pty_id: &str) -> bool {
    INSTRUMENTED.lock().contains(pty_id)
}

/// Test seam: forget every recorded id.
pub fn reset_instrumentation() {
    INSTRUMENTED.lock().clear();
}

/// Install OSC 133 prompt marks in a live shell.
///
/// Returns the PTY id on success. A second call for the same PTY is a no-op,
/// and a shell without a snippet reports an error rather than silently doing
/// nothing - the frontend treats both as "no command decorations".
#[tauri::command]
pub fn pty_enable_shell_integration(app: tauri::AppHandle, id: String) -> Result<String, String> {
    if INSTRUMENTED.lock().contains(&id) {
        return Ok(id);
    }
    let manager = app.state::<crate::zed_terminal::TerminalManager>();
    let payload = {
        let sessions = manager.sessions.lock();
        let session = sessions
            .get(&id)
            .ok_or_else(|| format!("Session {id} not found"))?;
        let snippet = integration_input(&session.shell)
            .ok_or_else(|| format!("No shell integration for {}", session.shell))?;
        let mut writer = session.writer.lock();
        writer
            .write_all(snippet.as_bytes())
            .map_err(|e| format!("Write failed: {e}"))?;
        writer.flush().map_err(|e| format!("Flush failed: {e}"))?;
        snippet
    };
    debug_assert!(!payload.is_empty());
    INSTRUMENTED.lock().insert(id.clone());
    tracing::info!(pty = %id, bytes = payload.len(), "installed OSC 133 shell integration");
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_and_pwsh_get_a_prompt_wrapper() {
        for shell in [
            "powershell.exe",
            "pwsh",
            "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
        ] {
            let snippet = integration_snippet(shell).expect("powershell must be instrumented");
            assert!(snippet.contains("133;A"));
            assert!(snippet.contains("133;D;"));
        }
    }

    #[test]
    fn bash_and_zsh_get_pre_prompt_hooks() {
        for shell in ["bash", "/bin/bash", "zsh", "/usr/local/bin/zsh"] {
            let snippet = integration_snippet(shell).expect("posix shells must be instrumented");
            assert!(snippet.contains("133;A"), "{shell} must emit a prompt mark");
            assert!(snippet.contains("133;D;"), "{shell} must emit an exit mark");
        }
    }

    #[test]
    fn unknown_shells_are_left_alone() {
        // cmd.exe has no equivalent hook, and a wrong guess would corrupt the
        // user's prompt - doing nothing is the only safe answer.
        for shell in ["cmd.exe", "nu.exe", "fish", ""] {
            assert!(
                integration_snippet(shell).is_none(),
                "{shell} must not be instrumented"
            );
            assert!(integration_input(shell).is_none());
        }
    }

    #[test]
    fn input_is_a_single_terminated_command() {
        let input = integration_input("bash").expect("bash is instrumented");
        assert!(input.ends_with("\r"));
        assert!(!input.contains("\r\n\r"));
        assert!(input.contains("PROMPT_COMMAND"));
    }

    #[test]
    fn powershell_snippet_preserves_the_existing_prompt() {
        // Wrapping without saving the old prompt would replace the user's
        // prompt with a bare `PS >`.
        let snippet = integration_snippet("powershell.exe").unwrap();
        assert!(snippet.contains("__haruBasePrompt"));
        assert!(snippet.contains("& $global:__haruBasePrompt"));
    }

    #[test]
    fn instrumentation_is_recorded_once_per_pty() {
        reset_instrumentation();
        assert!(!is_instrumented("pty-x"));
        INSTRUMENTED.lock().insert("pty-x".to_string());
        assert!(is_instrumented("pty-x"));
        reset_instrumentation();
        assert!(!is_instrumented("pty-x"));
    }
}
