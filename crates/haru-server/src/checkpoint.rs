//! Git checkpoints for the headless loop.
//!
//! Mirrors the desktop design: a checkpoint is a real commit built through a
//! throwaway index, pinned at `refs/haru/checkpoints/<id>`. HEAD, the branch and
//! the user's index are never touched, so a checkpoint can be created while a
//! task is editing the tree.

use std::path::Path;
use std::process::Command;

use haru_host::Checkpoint;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct DiffStat {
    pub files_changed: u32,
    pub insertions: u32,
    pub deletions: u32,
    pub untracked_files: u32,
}

pub fn is_repo(workspace: &Path) -> bool {
    git(workspace, &["rev-parse", "--git-dir"]).is_ok()
}

/// Create a checkpoint commit without moving HEAD or the real index.
pub fn create(workspace: &Path, data_dir: &Path, label: &str) -> Result<Checkpoint, String> {
    if !is_repo(workspace) {
        return Err("workspace is not a git repository".to_string());
    }
    let id = format!("cp-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let dir = data_dir.join("checkpoints");
    std::fs::create_dir_all(&dir).map_err(|e| format!("checkpoint dir: {e}"))?;
    let index = dir.join(format!("{id}.index"));
    let index_arg = index.to_string_lossy().to_string();

    let result = (|| -> Result<Checkpoint, String> {
        let head = match git(workspace, &["rev-parse", "--verify", "HEAD"]) {
            Ok(value) => Some(value.trim().to_string()),
            Err(_) => None,
        };
        if head.is_some() {
            git_with_index(workspace, &index_arg, &["read-tree", "HEAD"])?;
        }
        git_with_index(workspace, &index_arg, &["add", "-A"])?;
        let tree = git_with_index(workspace, &index_arg, &["write-tree"])?;
        let tree = tree.trim().to_string();

        let message = format!("haru checkpoint: {}", label.replace('\n', " "));
        let mut args = vec!["commit-tree", tree.as_str(), "-m", message.as_str()];
        if let Some(head) = head.as_deref() {
            args.push("-p");
            args.push(head);
        }
        let commit = git(workspace, &args)?;
        let commit = commit.trim().to_string();
        if commit.len() < 8 {
            return Err(format!("unexpected commit id: {commit:?}"));
        }
        let reference = format!("refs/haru/checkpoints/{id}");
        git(workspace, &["update-ref", &reference, &commit])?;
        let branch = git(workspace, &["rev-parse", "--abbrev-ref", "HEAD"])
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| value != "HEAD");

        Ok(Checkpoint {
            id,
            short: commit[..8].to_string(),
            commit,
            branch,
        })
    })();

    let _ = std::fs::remove_file(&index);
    result
}

fn git_with_index(workspace: &Path, index: &str, args: &[&str]) -> Result<String, String> {
    let mut command = crate::gitcmd::std_git(workspace);
    command.env("GIT_INDEX_FILE", index).args(args);
    run(command)
}

/// Delete a checkpoint pin (`refs/haru/checkpoints/<id>`). Called when a task
/// is pruned: the ref is what keeps the checkpoint commit reachable, so
/// dropping it lets git eventually reclaim the objects. Invalid ids are
/// ignored rather than allowed to name an arbitrary ref.
pub fn delete_ref(workspace: &Path, id: &str) {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return;
    }
    let reference = format!("refs/haru/checkpoints/{id}");
    let _ = git(workspace, &["update-ref", "-d", &reference]);
}

fn git(workspace: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = crate::gitcmd::std_git(workspace);
    command.args(args);
    run(command)
}

fn run(mut command: Command) -> Result<String, String> {
    let output = command
        .env("GIT_AUTHOR_NAME", "HARU")
        .env("GIT_AUTHOR_EMAIL", "haru@localhost")
        .env("GIT_COMMITTER_NAME", "HARU")
        .env("GIT_COMMITTER_EMAIL", "haru@localhost")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| format!("git spawn failed: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            stderr.trim().to_string()
        };
        return Err(truncate(&detail, 800));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Tracked changes relative to a checkpoint, plus untracked file count.
pub fn diff_stat(workspace: &Path, commit: &str) -> DiffStat {
    let mut stat = DiffStat::default();
    if let Ok(numstat) = git(workspace, &["diff", "--numstat", commit, "--"]) {
        for line in numstat.lines() {
            let mut parts = line.split('\t');
            let Some(insertions) = parts.next() else {
                continue;
            };
            let Some(deletions) = parts.next() else {
                continue;
            };
            if parts.next().is_none() {
                continue;
            }
            stat.files_changed += 1;
            stat.insertions += insertions.parse::<u32>().unwrap_or(0);
            stat.deletions += deletions.parse::<u32>().unwrap_or(0);
        }
    }
    if let Ok(untracked) = git(workspace, &["ls-files", "--others", "--exclude-standard"]) {
        stat.untracked_files = untracked
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count() as u32;
    }
    stat
}

/// Working-tree diff relative to a checkpoint. Truncated; callers cap output.
pub fn diff_text(workspace: &Path, commit: &str) -> Result<String, String> {
    let diff = git(
        workspace,
        &["diff", "--no-ext-diff", "--no-color", commit, "--"],
    )?;
    let untracked = git(workspace, &["ls-files", "--others", "--exclude-standard"])?;
    let mut out = diff;
    let untracked: Vec<&str> = untracked
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if !untracked.is_empty() {
        out.push_str("\n# untracked files (not in the diff)\n");
        for file in untracked {
            out.push_str(file);
            out.push('\n');
        }
    }
    Ok(truncate(&out, 120_000))
}

fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n... (truncated at {} bytes)", &text[..end], max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_repo() -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("haru-cp-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let data = root.join("data");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        git(&repo, &["init", "-q"]).unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&repo, &["add", "-A"]).unwrap();
        // commit-tree tests need an initial commit; use a temporary index path
        let index = data.join("init.index").to_string_lossy().to_string();
        git_with_index(&repo, &index, &["add", "-A"]).unwrap();
        let tree = git_with_index(&repo, &index, &["write-tree"]).unwrap();
        let commit = git(&repo, &["commit-tree", tree.trim(), "-m", "init"]).unwrap();
        git(&repo, &["update-ref", "HEAD", commit.trim()]).unwrap();
        let _ = std::fs::remove_file(&index);
        (repo, data)
    }

    #[test]
    fn checkpoint_pins_a_commit_without_moving_head() {
        let (repo, data) = temp_repo();
        let head = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        let cp = create(&repo, &data, "before edit").unwrap();
        std::fs::write(repo.join("a.txt"), "two\n").unwrap();
        std::fs::write(repo.join("new.txt"), "new\n").unwrap();
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).unwrap(), head);
        assert_eq!(
            git(&repo, &["cat-file", "-t", &cp.commit]).unwrap().trim(),
            "commit"
        );
        assert_eq!(
            git(&repo, &["show", &format!("{}:a.txt", cp.commit)]).unwrap(),
            "one\n"
        );
        let stat = diff_stat(&repo, &cp.commit);
        assert_eq!(stat.files_changed, 1);
        assert_eq!(stat.insertions, 1);
        assert_eq!(stat.deletions, 1);
        assert_eq!(stat.untracked_files, 1);
        let diff = diff_text(&repo, &cp.commit).unwrap();
        assert!(diff.contains("-one"));
        assert!(diff.contains("new.txt"));
    }

    #[test]
    fn deleting_a_checkpoint_ref_releases_the_pin() {
        let (repo, data) = temp_repo();
        let cp = create(&repo, &data, "pin").unwrap();
        let reference = format!("refs/haru/checkpoints/{}", cp.id);
        assert!(git(&repo, &["rev-parse", &reference]).is_ok());
        delete_ref(&repo, &cp.id);
        assert!(git(&repo, &["rev-parse", &reference]).is_err());
        // A malformed id never reaches an arbitrary ref.
        delete_ref(&repo, "../../heads/main");
        assert!(git(&repo, &["rev-parse", "HEAD"]).is_ok());
    }
}
