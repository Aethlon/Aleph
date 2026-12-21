//! In-process git status via libgit2.
//!
//! v0.1.0 forked the `git` binary on every status poll (every 3s). On
//! Windows that's an 80-250ms cold spawn before git even started doing
//! anything — half a second per status fetch on a slow disk. libgit2 in-proc
//! brings p50 to ~5-15ms on the same repo.
//!
//! We only use libgit2 for the **read-heavy hot path**: `status`, plus
//! `is_repo` detection. Writes (commit / push / pull / fetch) and the
//! existing branch/log/diff fetches still go through the subprocess in
//! `git::workspace` because:
//!
//!   1. Network-credential interaction (HTTPS prompts, SSH agent) is
//!      handled correctly by the user's installed git, not by libgit2.
//!   2. Diff and log have rich subprocess output formats already wired up
//!      to the renderer; rewriting them risks regressions for no win.
//!
//! If libgit2 fails for any reason (corrupt repo, permission denied,
//! exotic worktree), the caller falls back to the subprocess path.

use crate::git::GitStatus;

/// Open the repo at `dir` (or any ancestor) and compute status. Returns
/// `None` if libgit2 can't open the repo — caller should fall back.
pub fn fast_status(dir: &str) -> Option<GitStatus> {
    use git2::{Repository, StatusOptions, StatusShow};

    let repo = Repository::discover(dir).ok()?;

    let mut s = GitStatus::default();

    // ── HEAD + branch ─────────────────────────────────────────────────────
    if let Ok(head) = repo.head() {
        if head.is_branch() {
            s.branch = head.shorthand().map(|b| b.to_string());
        } else {
            s.branch = Some("HEAD".to_string());
        }
        if let Some(target) = head.target() {
            s.head = Some(format!("{}", target).chars().take(7).collect());
        }
    }

    // ── Ahead/behind vs upstream ──────────────────────────────────────────
    if let Ok(local_oid) = repo.refname_to_id("HEAD") {
        if let Ok(branch_ref) = repo.head() {
            if let Some(local_name) = branch_ref.shorthand() {
                let upstream_name = format!("{}@{{u}}", local_name);
                if let Ok(upstream_oid) = repo.refname_to_id(&upstream_name).or_else(|_| {
                    // Fallback: resolve via local branch's upstream config
                    repo.find_branch(local_name, git2::BranchType::Local)
                        .and_then(|b| b.upstream())
                        .and_then(|u| u.into_reference().resolve())
                        .and_then(|r| {
                            r.target()
                                .ok_or_else(|| git2::Error::from_str("no upstream target"))
                        })
                }) {
                    if let Ok((ahead, behind)) = repo.graph_ahead_behind(local_oid, upstream_oid) {
                        s.ahead = ahead as i32;
                        s.behind = behind as i32;
                    }
                }
            }
        }
    }

    // ── Working tree status ───────────────────────────────────────────────
    let mut opts = StatusOptions::new();
    opts.show(StatusShow::IndexAndWorkdir)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(false)
        .renames_index_to_workdir(false);

    let statuses = repo.statuses(Some(&mut opts)).ok()?;

    for entry in statuses.iter() {
        let st = entry.status();

        // Conflict bits trump everything else.
        if st.is_conflicted() {
            s.changed += 1;
            s.conflicted += 1;
            continue;
        }

        let mut counted = false;

        let staged_bits = git2::Status::INDEX_NEW
            | git2::Status::INDEX_MODIFIED
            | git2::Status::INDEX_DELETED
            | git2::Status::INDEX_RENAMED
            | git2::Status::INDEX_TYPECHANGE;
        if st.intersects(staged_bits) {
            s.staged += 1;
            counted = true;
        }

        let modified_bits = git2::Status::WT_MODIFIED
            | git2::Status::WT_DELETED
            | git2::Status::WT_RENAMED
            | git2::Status::WT_TYPECHANGE;
        if st.intersects(modified_bits) {
            s.modified += 1;
            counted = true;
        }

        if st.is_wt_new() {
            s.untracked += 1;
            counted = true;
        }

        if counted {
            s.changed += 1;
        }
    }

    Some(s)
}

/// Cheap "is this a repo?" probe via libgit2. v0.1.0 walked the parent
/// chain looking for `.git` folders; libgit2 does the same correctly
/// including worktrees and bare-with-gitdir-redirect cases.
pub fn fast_is_repo(dir: &str) -> bool {
    git2::Repository::discover(dir).is_ok()
}
