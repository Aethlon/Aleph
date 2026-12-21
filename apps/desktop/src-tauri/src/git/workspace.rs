use std::collections::HashMap;
use std::path::Path;
/// Git workspace async workers — all heavy git I/O happens on background threads
/// and results are sent back via mpsc channels consumed by AppState::tick().
use std::sync::mpsc;

use crate::git::git_command;

// Helper to format relative time
fn relative_time(time_secs: i64) -> String {
    let now = chrono::Utc::now().timestamp();
    let diff = now - time_secs;
    if diff < 0 {
        "in the future".to_string()
    } else if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        let mins = diff / 60;
        format!("{} minute{} ago", mins, if mins == 1 { "" } else { "s" })
    } else if diff < 86400 {
        let hrs = diff / 3600;
        format!("{} hour{} ago", hrs, if hrs == 1 { "" } else { "s" })
    } else if diff < 2592000 {
        let days = diff / 86400;
        format!("{} day{} ago", days, if days == 1 { "" } else { "s" })
    } else if diff < 31536000 {
        let months = diff / 2592000;
        format!("{} month{} ago", months, if months == 1 { "" } else { "s" })
    } else {
        let years = diff / 31536000;
        format!("{} year{} ago", years, if years == 1 { "" } else { "s" })
    }
}

// ── Rich file-list fetch ───────────────────────────────────────────────────────

/// Spawn a background thread that runs git status and sends
/// the entries back as a Vec of GitFileEntry.
#[allow(dead_code)]
pub fn fetch_file_list(dir: String, tx: mpsc::Sender<Vec<crate::state::GitFileEntry>>) {
    let files = run_file_list_sync(&dir);
    let _ = tx.send(files);
}

/// Synchronous file list — fast enough (<5 ms) to call from the key handler directly.
pub fn run_file_list_sync(dir: &str) -> Vec<crate::state::GitFileEntry> {
    run_file_list(dir)
}

fn run_file_list(dir: &str) -> Vec<crate::state::GitFileEntry> {
    let Ok(repo) = git2::Repository::discover(dir) else {
        return vec![];
    };
    let mut opts = git2::StatusOptions::new();
    opts.show(git2::StatusShow::IndexAndWorkdir)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(false)
        .renames_index_to_workdir(false);

    let Ok(statuses) = repo.statuses(Some(&mut opts)) else {
        return vec![];
    };
    let mut result = Vec::new();

    for entry in statuses.iter() {
        let Some(path) = entry.path() else { continue };
        let st = entry.status();
        let mut x = ' ';
        let mut y = ' ';

        if st.is_conflicted() {
            x = 'U';
            y = 'U';
        } else {
            if st.intersects(git2::Status::INDEX_NEW) {
                x = 'A';
            } else if st.intersects(git2::Status::INDEX_MODIFIED) {
                x = 'M';
            } else if st.intersects(git2::Status::INDEX_DELETED) {
                x = 'D';
            } else if st.intersects(git2::Status::INDEX_RENAMED) {
                x = 'R';
            } else if st.intersects(git2::Status::INDEX_TYPECHANGE) {
                x = 'T';
            }

            if st.is_wt_new() {
                y = '?';
            } else if st.intersects(git2::Status::WT_MODIFIED) {
                y = 'M';
            } else if st.intersects(git2::Status::WT_DELETED) {
                y = 'D';
            } else if st.intersects(git2::Status::WT_RENAMED) {
                y = 'R';
            } else if st.intersects(git2::Status::WT_TYPECHANGE) {
                y = 'T';
            }
        }

        result.push(crate::state::GitFileEntry {
            path: path.to_string(),
            x,
            y,
        });
    }

    result
}

// ── Inline diff ───────────────────────────────────────────────────────────────

/// Fetch `git diff` (unstaged) + `git diff --staged` for a file and return combined lines.
pub fn fetch_diff(dir: String, path: String, tx: mpsc::Sender<Vec<String>>) {
    std::thread::spawn(move || {
        let Ok(repo) = git2::Repository::discover(&dir) else {
            let _ = tx.send(vec!["Could not open repository".to_string()]);
            return;
        };

        let mut lines = Vec::new();

        // Unstaged diff
        let mut unstaged_lines = Vec::new();
        let mut opts = git2::DiffOptions::new();
        opts.pathspec(&path);
        opts.context_lines(5);
        if let Ok(diff) = repo.diff_index_to_workdir(None, Some(&mut opts)) {
            let _ = diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
                let content = String::from_utf8_lossy(line.content()).to_string();
                let prefix = match line.origin() {
                    '+' => "+",
                    '-' => "-",
                    ' ' => " ",
                    _ => "",
                };
                unstaged_lines.push(format!("{}{}", prefix, content.trim_end()));
                true
            });
        }

        if !unstaged_lines.is_empty() {
            lines.push("── unstaged ──────────────────────────────".to_string());
            lines.extend(unstaged_lines);
        }

        // Staged diff
        let mut staged_lines = Vec::new();
        let mut opts = git2::DiffOptions::new();
        opts.pathspec(&path);
        opts.context_lines(5);

        let head_tree = repo.head().and_then(|h| h.peel_to_tree()).ok();

        if let Ok(diff) = repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts)) {
            let _ = diff.print(git2::DiffFormat::Patch, |_delta, _hunk, line| {
                let content = String::from_utf8_lossy(line.content()).to_string();
                let prefix = match line.origin() {
                    '+' => "+",
                    '-' => "-",
                    ' ' => " ",
                    _ => "",
                };
                staged_lines.push(format!("{}{}", prefix, content.trim_end()));
                true
            });
        }

        if !staged_lines.is_empty() {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push("── staged ────────────────────────────────".to_string());
            lines.extend(staged_lines);
        }

        if lines.is_empty() {
            lines.push("No diff — file may be untracked. Use 'git add' to stage.".to_string());
        }

        let _ = tx.send(lines);
    });
}

// ── Branch list ───────────────────────────────────────────────────────────────

pub fn fetch_branches(dir: String, tx: mpsc::Sender<Vec<String>>) {
    std::thread::spawn(move || {
        let Ok(repo) = git2::Repository::discover(&dir) else {
            let _ = tx.send(vec!["(could not list branches)".to_string()]);
            return;
        };

        let mut branches = Vec::new();
        if let Ok(list) = repo.branches(Some(git2::BranchType::Local)) {
            for entry in list.flatten() {
                let (branch, _type) = entry;
                if let Ok(Some(name)) = branch.name() {
                    let is_head = branch.is_head();
                    let head_char = if is_head { "*" } else { " " };
                    let upstream_str = if let Ok(upstream) = branch.upstream() {
                        if let Ok(Some(u_name)) = upstream.name() {
                            format!("  {}", u_name)
                        } else {
                            String::new()
                        }
                    } else {
                        String::new()
                    };
                    branches.push(format!("{} {}{}", head_char, name, upstream_str));
                }
            }
        }

        let _ = tx.send(branches);
    });
}

// ── Commit log ────────────────────────────────────────────────────────────────

pub fn fetch_log(dir: String, tx: mpsc::Sender<Vec<String>>) {
    std::thread::spawn(move || {
        let Ok(repo) = git2::Repository::discover(&dir) else {
            let _ = tx.send(vec!["(could not read log)".to_string()]);
            return;
        };

        let mut ref_map: HashMap<git2::Oid, Vec<String>> = HashMap::new();
        if let Ok(refs) = repo.references() {
            for r in refs.flatten() {
                if let Some(target) = r.target() {
                    let name = r.shorthand().unwrap_or("").to_string();
                    if !name.is_empty() {
                        let display_name = if r.is_tag() {
                            format!("tag: {}", name)
                        } else {
                            name
                        };
                        ref_map.entry(target).or_default().push(display_name);
                    }
                }
            }
        }

        if let Ok(head_ref) = repo.head() {
            if let Some(target_ref) = head_ref.symbolic_target() {
                let target_name = target_ref.strip_prefix("refs/heads/").unwrap_or(target_ref);
                if let Some(target_oid) = head_ref.resolve().ok().and_then(|r| r.target()) {
                    ref_map
                        .entry(target_oid)
                        .or_default()
                        .insert(0, format!("HEAD -> {}", target_name));
                }
            } else if let Some(target_oid) = head_ref.target() {
                ref_map
                    .entry(target_oid)
                    .or_default()
                    .insert(0, "HEAD".to_string());
            }
        }

        let mut walk = match repo.revwalk() {
            Ok(w) => w,
            Err(_) => {
                let _ = tx.send(vec!["(could not walk commits)".to_string()]);
                return;
            }
        };

        if walk.push_head().is_err() {
            let _ = tx.send(vec![]);
            return;
        }

        let mut lines = Vec::new();
        for id in walk.take(50).flatten() {
            if let Ok(commit) = repo.find_commit(id) {
                let hash = id.to_string();
                let author = commit.author().name().unwrap_or("Unknown").to_string();
                let date = relative_time(commit.time().seconds());
                let message = commit.summary().unwrap_or("").to_string();

                let refs = ref_map.get(&id).map(|r| r.join(", ")).unwrap_or_default();

                lines.push(format!("{}|{}|{}|{}|{}", hash, author, date, message, refs));
            }
        }

        let _ = tx.send(lines);
    });
}

/// Fetch log with diff stats for per-commit change counts (insertions/deletions).
/// Returns lines in format: COMMIT:hash|parents|author|date|message|refs|insertions|deletions
pub fn fetch_log_rich(dir: String, tx: mpsc::Sender<Vec<String>>) {
    std::thread::spawn(move || {
        let Ok(repo) = git2::Repository::discover(&dir) else {
            let _ = tx.send(vec!["(could not read log)".to_string()]);
            return;
        };

        let mut ref_map: HashMap<git2::Oid, Vec<String>> = HashMap::new();
        if let Ok(refs) = repo.references() {
            for r in refs.flatten() {
                if let Some(target) = r.target() {
                    let name = r.shorthand().unwrap_or("").to_string();
                    if !name.is_empty() {
                        let display_name = if r.is_tag() {
                            format!("tag: {}", name)
                        } else {
                            name
                        };
                        ref_map.entry(target).or_default().push(display_name);
                    }
                }
            }
        }

        if let Ok(head_ref) = repo.head() {
            if let Some(target_ref) = head_ref.symbolic_target() {
                let target_name = target_ref.strip_prefix("refs/heads/").unwrap_or(target_ref);
                if let Some(target_oid) = head_ref.resolve().ok().and_then(|r| r.target()) {
                    ref_map
                        .entry(target_oid)
                        .or_default()
                        .insert(0, format!("HEAD -> {}", target_name));
                }
            } else if let Some(target_oid) = head_ref.target() {
                ref_map
                    .entry(target_oid)
                    .or_default()
                    .insert(0, "HEAD".to_string());
            }
        }

        let mut walk = match repo.revwalk() {
            Ok(w) => w,
            Err(_) => {
                let _ = tx.send(vec!["(could not walk commits)".to_string()]);
                return;
            }
        };

        if walk.push_head().is_err() {
            let _ = tx.send(vec![]);
            return;
        }

        let mut lines = Vec::new();
        let mut count = 0;
        for id in walk.take(100).flatten() {
            if let Ok(commit) = repo.find_commit(id) {
                count += 1;
                let hash = id.to_string();
                let parents: Vec<String> = commit.parents().map(|p| p.id().to_string()).collect();
                let parents_str = parents.join(" ");
                let author = commit.author().name().unwrap_or("Unknown").to_string();
                let date = relative_time(commit.time().seconds());
                let message = commit.summary().unwrap_or("").to_string();

                let refs = ref_map.get(&id).map(|r| r.join(", ")).unwrap_or_default();

                let mut insertions = 0;
                let mut deletions = 0;

                if count <= 30 {
                    if commit.parent_count() > 0 {
                        if let Ok(parent) = commit.parent(0) {
                            if let (Ok(tree), Ok(parent_tree)) = (commit.tree(), parent.tree()) {
                                if let Ok(diff) =
                                    repo.diff_tree_to_tree(Some(&parent_tree), Some(&tree), None)
                                {
                                    if let Ok(stats) = diff.stats() {
                                        insertions = stats.insertions() as u64;
                                        deletions = stats.deletions() as u64;
                                    }
                                }
                            }
                        }
                    } else if let Ok(tree) = commit.tree() {
                        // First commit: diff against empty tree
                        if let Ok(diff) = repo.diff_tree_to_tree(None, Some(&tree), None) {
                            if let Ok(stats) = diff.stats() {
                                insertions = stats.insertions() as u64;
                                deletions = stats.deletions() as u64;
                            }
                        }
                    }
                }

                lines.push(format!(
                    "{}|{}|{}|{}|{}|{}|{}|{}",
                    hash, parents_str, author, date, message, refs, insertions, deletions
                ));
            }
        }

        let _ = tx.send(lines);
    });
}

// ── Stash list ────────────────────────────────────────────────────────────────

pub fn fetch_stash(dir: String, tx: mpsc::Sender<Vec<String>>) {
    std::thread::spawn(move || {
        let Ok(mut repo) = git2::Repository::discover(&dir) else {
            let _ = tx.send(vec!["(could not read stash)".to_string()]);
            return;
        };

        let mut stashes = Vec::new();
        let res = repo.stash_foreach(|idx, msg, _oid| {
            stashes.push(format!("stash@{{{}}}: {}", idx, msg));
            true
        });

        if res.is_err() || stashes.is_empty() {
            let _ = tx.send(vec!["(no stashes)".to_string()]);
        } else {
            let _ = tx.send(stashes);
        }
    });
}

// ── Git actions (stage / unstage / discard / commit) ──────────────────────────

pub fn stage_file(dir: &str, path: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let mut index = repo.index().map_err(|e| e.to_string())?;
    if path == "." {
        index
            .add_all(["*"].iter(), git2::IndexAddOption::DEFAULT, None)
            .map_err(|e| e.to_string())?;
    } else {
        index.add_path(Path::new(path)).map_err(|e| e.to_string())?;
    }
    index.write().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn unstage_file(dir: &str, path: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let head = repo.head().map_err(|e| e.to_string())?;
    let commit = head.peel_to_commit().map_err(|e| e.to_string())?;
    let obj = commit.into_object();
    if path == "." {
        repo.reset_default(Some(&obj), ["*"].iter())
            .map_err(|e| e.to_string())?;
    } else {
        repo.reset_default(Some(&obj), [path].iter())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn discard_file(dir: &str, path: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let mut checkout_opts = git2::build::CheckoutBuilder::new();
    checkout_opts.force().path(path);
    repo.checkout_index(None, Some(&mut checkout_opts))
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn commit(dir: &str, message: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let mut index = repo.index().map_err(|e| e.to_string())?;
    let tree_id = index.write_tree().map_err(|e| e.to_string())?;
    let tree = repo.find_tree(tree_id).map_err(|e| e.to_string())?;

    let signature = repo.signature().map_err(|e| e.to_string())?;

    let mut parents = Vec::new();
    if let Ok(head) = repo.head() {
        if let Ok(commit) = head.peel_to_commit() {
            parents.push(commit);
        }
    }

    let parent_refs: Vec<&git2::Commit> = parents.iter().collect();

    repo.commit(
        Some("HEAD"),
        &signature,
        &signature,
        message,
        &tree,
        &parent_refs,
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

pub fn checkout_branch(dir: &str, branch: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let ref_name = format!("refs/heads/{}", branch);
    let obj = repo.revparse_single(&ref_name).map_err(|e| e.to_string())?;
    let mut checkout_opts = git2::build::CheckoutBuilder::new();
    checkout_opts.safe();
    repo.checkout_tree(&obj, Some(&mut checkout_opts))
        .map_err(|e| e.to_string())?;
    repo.set_head(&ref_name).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn create_branch(dir: &str, branch: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let head = repo.head().map_err(|e| e.to_string())?;
    let commit = head.peel_to_commit().map_err(|e| e.to_string())?;
    repo.branch(branch, &commit, false)
        .map_err(|e| e.to_string())?;
    checkout_branch(dir, branch)?;
    Ok(())
}

pub fn apply_stash(dir: &str, index: usize) -> Result<(), String> {
    git_run(dir, &["stash", "pop", &format!("stash@{{{index}}}")])
}

pub fn drop_stash(dir: &str, index: usize) -> Result<(), String> {
    git_run(dir, &["stash", "drop", &format!("stash@{{{index}}}")])
}

pub fn cherry_pick(dir: &str, hash: &str) -> Result<(), String> {
    git_run(dir, &["cherry-pick", hash])
}

pub fn merge_branch(dir: &str, branch: &str, no_ff: bool) -> Result<(), String> {
    if no_ff {
        git_run(dir, &["merge", "--no-ff", branch])
    } else {
        git_run(dir, &["merge", branch])
    }
}

pub fn rebase_branch(dir: &str, branch: &str) -> Result<(), String> {
    git_run(dir, &["rebase", branch])
}

pub fn delete_branch(dir: &str, branch: &str, force: bool) -> Result<(), String> {
    // Use git rather than libgit2 so the safety check is the same one the
    // command line enforces: -d refuses an unmerged branch, -D is the explicit
    // force. The old code ignored `_force` and deleted unconditionally.
    let flag = if force { "-D" } else { "-d" };
    git_run(dir, &["branch", flag, branch])
}

pub fn rename_branch(dir: &str, old_name: &str, new_name: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let mut local_branch = repo
        .find_branch(old_name, git2::BranchType::Local)
        .map_err(|e| e.to_string())?;
    local_branch
        .rename(new_name, false)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn stash_save(dir: &str, message: &str) -> Result<(), String> {
    if message.is_empty() {
        git_run(dir, &["stash", "push"])
    } else {
        git_run(dir, &["stash", "push", "-m", message])
    }
}

pub fn stash_apply(dir: &str, index: usize) -> Result<(), String> {
    git_run(dir, &["stash", "apply", &format!("stash@{{{index}}}")])
}

pub fn remote_add(dir: &str, name: &str, url: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    repo.remote(name, url).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn remote_remove(dir: &str, name: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    repo.remote_delete(name).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn reset_hard(dir: &str, target: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let obj = repo.revparse_single(target).map_err(|e| e.to_string())?;
    repo.reset(&obj, git2::ResetType::Hard, None)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn reset_soft(dir: &str, target: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let obj = repo.revparse_single(target).map_err(|e| e.to_string())?;
    repo.reset(&obj, git2::ResetType::Soft, None)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn reset_mixed(dir: &str, target: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let obj = repo.revparse_single(target).map_err(|e| e.to_string())?;
    repo.reset(&obj, git2::ResetType::Mixed, None)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn create_tag(dir: &str, tag: &str, message: &str) -> Result<(), String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let head = repo
        .head()
        .map_err(|e| e.to_string())?
        .peel_to_commit()
        .map_err(|e| e.to_string())?;
    let obj = head.into_object();
    if message.is_empty() {
        repo.tag_lightweight(tag, &obj, false)
            .map_err(|e| e.to_string())?;
    } else {
        let sig = repo.signature().map_err(|e| e.to_string())?;
        repo.tag(tag, &obj, &sig, message, false)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn fetch_remote_branches(dir: String, tx: std::sync::mpsc::Sender<Vec<String>>) {
    std::thread::spawn(move || {
        let Ok(repo) = git2::Repository::discover(&dir) else {
            let _ = tx.send(vec![]);
            return;
        };
        let mut branches = Vec::new();
        if let Ok(list) = repo.branches(Some(git2::BranchType::Remote)) {
            for entry in list.flatten() {
                let (branch, _type) = entry;
                if let Ok(Some(name)) = branch.name() {
                    if !name.contains("HEAD") {
                        branches.push(name.to_string());
                    }
                }
            }
        }
        let _ = tx.send(branches);
    });
}

pub fn fetch_tags(dir: String, tx: std::sync::mpsc::Sender<Vec<String>>) {
    std::thread::spawn(move || {
        let Ok(repo) = git2::Repository::discover(&dir) else {
            let _ = tx.send(vec![]);
            return;
        };
        let mut tags = Vec::new();
        if let Ok(tag_names) = repo.tag_names(None) {
            for name in tag_names.iter().flatten() {
                tags.push(name.to_string());
            }
        }
        let _ = tx.send(tags);
    });
}

fn git_run(dir: &str, args: &[&str]) -> Result<(), String> {
    let out = git_command(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}
