//! Cancellable subprocess execution for validators.
//!
//! The synchronous validator paths block on `Command::output()`. When the run
//! loop wrapped them in `spawn_blocking`, dropping the future (run deadline,
//! Stop, closing window) could not stop the blocking task: cargo, tsc or node
//! kept running to completion with nobody waiting for the result.
//!
//! These paths convert the same hidden command into a tokio child with
//! `kill_on_drop`, so cancelling the caller terminates the check instead of
//! leaving it behind.

use std::process::Output;

/// Run a hidden command to completion, killing the child if the future is
/// dropped.
pub async fn hidden_output(command: std::process::Command) -> std::io::Result<Output> {
    let mut command = tokio::process::Command::from(command);
    // If the caller's task is cancelled, do not leave cargo/tsc/node behind.
    command.kill_on_drop(true);
    command.output().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_missing_program_is_an_error_not_a_panic() {
        let error = hidden_output(crate::proc::hidden_cmd("haru-no-such-validator-program"))
            .await
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[tokio::test]
    async fn a_finished_command_returns_its_status_and_output() {
        #[cfg(windows)]
        let mut command = crate::proc::hidden_cmd("cmd");
        #[cfg(windows)]
        command.args(["/C", "echo hello & exit 3"]);
        #[cfg(not(windows))]
        let mut command = crate::proc::hidden_cmd("sh");
        #[cfg(not(windows))]
        command.args(["-c", "echo hello; exit 3"]);

        let output = hidden_output(command).await.unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert!(String::from_utf8_lossy(&output.stdout).contains("hello"));
    }

    /// Dropping the future must kill the child: the delayed marker can never
    /// appear once the check is cancelled.
    #[tokio::test]
    async fn dropping_the_future_kills_the_child() {
        let dir =
            std::env::temp_dir().join(format!("haru-validator-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("finished");

        // The marker is relative so the script never needs a quoted path.
        #[cfg(windows)]
        let mut command = {
            let mut command = crate::proc::hidden_cmd("cmd");
            command.args(["/C", "ping -n 2 127.0.0.1 >nul & echo done> finished"]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = crate::proc::hidden_cmd("sh");
            command.args(["-c", "sleep 1; echo done > finished"]);
            command
        };
        command.current_dir(&dir);

        let outcome = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            hidden_output(command),
        )
        .await;
        assert!(outcome.is_err(), "the check should still be running");

        // Longer than the child's own delay: an un-killed child would have
        // written the marker by now.
        tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
        assert!(!marker.exists(), "a cancelled check kept running");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
