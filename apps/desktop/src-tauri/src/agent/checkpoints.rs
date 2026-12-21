//! Per-thread git checkpoints.
//!
//! A checkpoint is a commit built from the current working tree through a
//! throwaway index, then pinned under `refs/haru/checkpoints/<id>`. Building it
//! never moves HEAD, never switches branches and never touches the user's real
//! index. It captures tracked files and untracked, non-ignored files, including
//! deletions.
//!
//! Restore writes that tree back into the checkout, removes files that appeared
//! after the checkpoint, and first saves a "Before restoring" checkpoint so the
//! restore itself can be undone. Ignored files (`node_modules`, `.env`, build
//! output) are left alone in both directions.

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadCheckpoint {
    pub id: String,
    pub thread_id: String,
    pub project_dir: String,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub head: String,
    pub snapshot_ref: String,
    pub label: String,
    pub session_id: Option<String>,
    pub changed_files: u32,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointRestoreResult {
    /// Files written back from the checkpoint.
    pub restored: usize,
    /// Files created after the checkpoint that were removed.
    pub removed: usize,
    /// Safety checkpoint captured immediately before the restore.
    pub pre_restore_checkpoint_id: String,
    pub head: String,
}

/// One file changed between a checkpoint and the current working tree.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointDiffFile {
    pub path: String,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
}

/// The precise "what would change if I restored this checkpoint" payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointDiff {
    pub checkpoint_id: String,
    pub files: Vec<CheckpointDiffFile>,
    pub additions: u32,
    pub deletions: u32,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn db_conn(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS harness_thread_checkpoints (
           id TEXT PRIMARY KEY,
           thread_id TEXT NOT NULL,
           project_dir TEXT NOT NULL,
           worktree TEXT,
           branch TEXT,
           head TEXT NOT NULL,
           snapshot_ref TEXT NOT NULL,
           label TEXT NOT NULL,
           session_id TEXT,
           changed_files INTEGER NOT NULL DEFAULT 0,
           created_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_harness_thread_checkpoints_thread
           ON harness_thread_checkpoints (thread_id, created_at_ms DESC);",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

fn row_checkpoint(row: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadCheckpoint> {
    Ok(ThreadCheckpoint {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        project_dir: row.get(2)?,
        worktree: row.get(3)?,
        branch: row.get(4)?,
        head: row.get(5)?,
        snapshot_ref: row.get(6)?,
        label: row.get(7)?,
        session_id: row.get(8)?,
        changed_files: row.get::<_, i64>(9)?.max(0) as u32,
        created_at_ms: row.get(10)?,
    })
}

fn insert_checkpoint(app: &AppHandle, checkpoint: &ThreadCheckpoint) -> Result<(), String> {
    let conn = db_conn(app)?;
    conn.execute(
        "INSERT INTO harness_thread_checkpoints
           (id, thread_id, project_dir, worktree, branch, head, snapshot_ref,
            label, session_id, changed_files, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            &checkpoint.id,
            &checkpoint.thread_id,
            &checkpoint.project_dir,
            &checkpoint.worktree,
            &checkpoint.branch,
            &checkpoint.head,
            &checkpoint.snapshot_ref,
            &checkpoint.label,
            &checkpoint.session_id,
            checkpoint.changed_files as i64,
            checkpoint.created_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn checkpoint_by_id(app: &AppHandle, id: &str) -> Result<Option<ThreadCheckpoint>, String> {
    let conn = db_conn(app)?;
    conn.query_row(
        "SELECT id, thread_id, project_dir, worktree, branch, head, snapshot_ref,
                label, session_id, changed_files, created_at_ms
         FROM harness_thread_checkpoints WHERE id = ?1",
        params![id],
        row_checkpoint,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn checkpoints_for_thread(
    app: &AppHandle,
    thread_id: &str,
) -> Result<Vec<ThreadCheckpoint>, String> {
    let conn = db_conn(app)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, thread_id, project_dir, worktree, branch, head, snapshot_ref,
                    label, session_id, changed_files, created_at_ms
             FROM harness_thread_checkpoints
             WHERE thread_id = ?1
             ORDER BY created_at_ms DESC LIMIT 100",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![thread_id], row_checkpoint)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/* ------------------------------------------------------------------------- */
/* Git plumbing                                                              */
/* ------------------------------------------------------------------------- */

struct TempIndex {
    path: PathBuf,
}

impl TempIndex {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "haru-checkpoint-{}-{}.index",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        Self { path }
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let lock = PathBuf::from(format!("{}.lock", self.path.to_string_lossy()));
        let _ = fs::remove_file(lock);
    }
}

fn git_text(dir: &str, args: &[&str]) -> Result<String, String> {
    let output = crate::git::git_command(dir)
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            stderr
        })
    }
}

fn git_bytes(dir: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = crate::git::git_command(dir)
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            stderr
        })
    }
}

fn git_with_index(
    dir: &str,
    args: &[&str],
    index: &Path,
    stdin: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let mut command = crate::git::git_command(dir);
    command.env("GIT_INDEX_FILE", index).args(args);
    match stdin {
        Some(bytes) => {
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = command
                .spawn()
                .map_err(|e| format!("could not run git: {e}"))?;
            if let Some(mut pipe) = child.stdin.take() {
                pipe.write_all(bytes)
                    .map_err(|e| format!("could not feed git: {e}"))?;
            }
            let output = child
                .wait_with_output()
                .map_err(|e| format!("git wait failed: {e}"))?;
            if output.status.success() {
                Ok(output.stdout)
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(if stderr.is_empty() {
                    format!("git {} failed", args.join(" "))
                } else {
                    stderr
                })
            }
        }
        None => {
            let output = command
                .output()
                .map_err(|e| format!("could not run git: {e}"))?;
            if output.status.success() {
                Ok(output.stdout)
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                Err(if stderr.is_empty() {
                    format!("git {} failed", args.join(" "))
                } else {
                    stderr
                })
            }
        }
    }
}

fn repo_root(dir: &str) -> Result<String, String> {
    git_text(dir, &["rev-parse", "--show-toplevel"])
}

struct SnapshotTree {
    head: String,
    commit: String,
    branch: Option<String>,
    changed_files: u32,
}

/// Write the current working tree to a tree object and commit it, without
/// touching HEAD, the branch or the real index.
fn snapshot_working_tree(dir: &str, message: &str) -> Result<SnapshotTree, String> {
    let root = repo_root(dir)?;
    let head = git_text(&root, &["rev-parse", "HEAD"])?;
    let branch = git_text(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).ok();
    let index = TempIndex::new();

    git_with_index(&root, &["read-tree", "HEAD"], &index.path, None)?;
    git_with_index(&root, &["add", "-A", "--", "."], &index.path, None)?;
    let tree_bytes = git_with_index(&root, &["write-tree"], &index.path, None)?;
    let tree = String::from_utf8_lossy(&tree_bytes).trim().to_string();
    if tree.is_empty() {
        return Err("git write-tree returned no tree".to_string());
    }

    let changed_bytes = git_bytes(
        &root,
        &["diff", "--name-only", "-z", "--no-renames", &head, &tree],
    )?;
    let changed_files = split_nul(&changed_bytes).len() as u32;

    let commit = git_text(
        &root,
        &[
            "-c",
            "user.name=HARU Checkpoint",
            "-c",
            "user.email=haru@localhost",
            "commit-tree",
            &tree,
            "-p",
            &head,
            "-m",
            message,
        ],
    )?;

    Ok(SnapshotTree {
        head,
        commit,
        branch: branch.filter(|b| b != "HEAD"),
        changed_files,
    })
}

fn split_nul(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).to_string())
        .collect()
}

/// Resolve a git-relative path against the checkout without allowing traversal.
fn safe_join(root: &str, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if rel.is_absolute() {
        return Err(format!("checkpoint path is absolute: {relative}"));
    }
    for component in rel.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            _ => return Err(format!("checkpoint path escapes the checkout: {relative}")),
        }
    }
    Ok(Path::new(root).join(rel))
}

struct RestoreStats {
    restored: usize,
    removed: usize,
}

/// Write `commit` back into the checkout. Files absent from the checkpoint are
/// removed; ignored files are never part of either tree, so they survive.
fn restore_working_tree(dir: &str, commit: &str) -> Result<RestoreStats, String> {
    let root = repo_root(dir)?;
    git_text(&root, &["cat-file", "-e", &format!("{commit}^{{commit}}")])?;
    let index = TempIndex::new();

    // Current working tree, including staged and untracked non-ignored files.
    git_with_index(&root, &["read-tree", "HEAD"], &index.path, None)?;
    git_with_index(&root, &["add", "-A", "--", "."], &index.path, None)?;
    let current_bytes = git_with_index(&root, &["write-tree"], &index.path, None)?;
    let current = String::from_utf8_lossy(&current_bytes).trim().to_string();

    // `--no-renames` keeps renames as an add + a delete, so both sides are
    // handled by the two path lists below.
    let restore_bytes = git_bytes(
        &root,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=d",
            &current,
            commit,
        ],
    )?;
    let extra_bytes = git_bytes(
        &root,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=A",
            commit,
            &current,
        ],
    )?;

    let restore_paths = split_nul(&restore_bytes);
    let extra_paths = split_nul(&extra_bytes);

    // Remove paths that only exist in the current tree *before* writing the
    // checkpoint, so a file cannot block a directory of the same name.
    let mut removed = 0usize;
    for relative in &extra_paths {
        let path = safe_join(&root, relative)?;
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() || meta.file_type().is_symlink() => {
                if fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
            }
            Ok(meta) if meta.is_dir() => {
                // Git tracks files, not directories; a directory here means the
                // path changed shape. Leave it rather than delete user data.
                let _ = meta;
            }
            _ => {}
        }
        prune_empty_parents(&root, &path);
    }

    if !restore_paths.is_empty() {
        let mut stdin = Vec::new();
        for path in &restore_paths {
            stdin.extend_from_slice(path.as_bytes());
            stdin.push(0);
        }
        git_with_index(&root, &["read-tree", commit], &index.path, None)?;
        git_with_index(
            &root,
            &["checkout-index", "--stdin", "-z", "-f"],
            &index.path,
            Some(&stdin),
        )?;
    }

    Ok(RestoreStats {
        restored: restore_paths.len(),
        removed,
    })
}

fn prune_empty_parents(root: &str, path: &Path) {
    let root = Path::new(root);
    let mut current = path.parent();
    while let Some(dir) = current {
        if dir == root || !dir.starts_with(root) {
            break;
        }
        match fs::remove_dir(dir) {
            Ok(()) => current = dir.parent(),
            Err(_) => break,
        }
    }
}

/* ------------------------------------------------------------------------- */
/* Public operations + Tauri commands                                        */
/* ------------------------------------------------------------------------- */

fn checkout_for(project_dir: &str, worktree: Option<&str>) -> String {
    worktree
        .filter(|w| !w.trim().is_empty())
        .unwrap_or(project_dir)
        .to_string()
}

/// A checkpoint during a live write is a photograph of a moving object. Both
/// the desktop and any future remote caller get the same refusal.
fn thread_is_running(thread_id: &str) -> bool {
    crate::agent::harness::SESSIONS
        .lock()
        .values()
        .any(|session| {
            session.status == "running"
                && (session.thread_id.as_deref() == Some(thread_id)
                    || session.session_id == thread_id)
        })
}

fn create_checkpoint(
    app: &AppHandle,
    thread_id: &str,
    project_dir: &str,
    worktree: Option<String>,
    session_id: Option<String>,
    label: Option<String>,
) -> Result<ThreadCheckpoint, String> {
    create_checkpoint_inner(
        app,
        thread_id,
        project_dir,
        worktree,
        session_id,
        label,
        false,
    )
}

/// The run loop snapshots the checkout before its first edit. At that point the
/// session is already registered as running, so the public "stop the run first"
/// guard would reject the only checkpoint that makes the run undoable.
pub(crate) fn create_auto_checkpoint(
    app: &AppHandle,
    thread_id: &str,
    project_dir: &str,
    worktree: Option<String>,
    session_id: Option<String>,
    label: Option<String>,
) -> Result<ThreadCheckpoint, String> {
    create_checkpoint_inner(
        app,
        thread_id,
        project_dir,
        worktree,
        session_id,
        label,
        true,
    )
}

fn create_checkpoint_inner(
    app: &AppHandle,
    thread_id: &str,
    project_dir: &str,
    worktree: Option<String>,
    session_id: Option<String>,
    label: Option<String>,
    allow_running: bool,
) -> Result<ThreadCheckpoint, String> {
    if thread_id.trim().is_empty() {
        return Err("A checkpoint needs a thread id".to_string());
    }
    if !allow_running && thread_is_running(thread_id) {
        return Err("Stop the running session before snapshotting this thread".to_string());
    }
    let checkout = checkout_for(project_dir, worktree.as_deref());
    if !Path::new(&checkout).exists() {
        return Err(format!("Checkout not found: {checkout}"));
    }
    if allow_running {
        // A pre-edit snapshot is on the critical path of the edit. A checkout
        // with thousands of dirty paths is not a worktree the user wants us to
        // spend minutes indexing; skip the automatic checkpoint and let the
        // explicit header action handle it.
        let dirty = git_text(&checkout, &["status", "--porcelain"]).unwrap_or_default();
        if dirty.lines().count() > 500 {
            return Err(
                "automatic checkpoint skipped: more than 500 changed paths in this checkout"
                    .to_string(),
            );
        }
    }
    let label = label
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| format!("Checkpoint {}", chrono::Local::now().format("%b %d, %H:%M")));
    let id = format!("ckpt-{}", uuid::Uuid::new_v4());
    let snapshot = snapshot_working_tree(&checkout, &format!("HARU checkpoint: {label}"))?;
    let snapshot_ref = format!("refs/haru/checkpoints/{id}");

    if let Err(e) = git_text(&checkout, &["update-ref", &snapshot_ref, &snapshot.commit]) {
        return Err(format!("Could not pin checkpoint ref: {e}"));
    }

    let checkpoint = ThreadCheckpoint {
        id,
        thread_id: thread_id.to_string(),
        project_dir: project_dir.to_string(),
        worktree,
        branch: snapshot.branch,
        head: snapshot.head,
        snapshot_ref: snapshot_ref.clone(),
        label,
        session_id,
        changed_files: snapshot.changed_files,
        created_at_ms: now_ms(),
    };

    if let Err(e) = insert_checkpoint(app, &checkpoint) {
        let _ = git_text(&checkout, &["update-ref", "-d", &snapshot_ref]);
        return Err(e);
    }
    Ok(checkpoint)
}

fn restore_checkpoint(
    app: &AppHandle,
    checkpoint_id: &str,
) -> Result<CheckpointRestoreResult, String> {
    let checkpoint = checkpoint_by_id(app, checkpoint_id)?
        .ok_or_else(|| format!("Checkpoint not found: {checkpoint_id}"))?;
    if thread_is_running(&checkpoint.thread_id) {
        return Err("Stop the running session before restoring this thread".to_string());
    }
    let checkout = checkout_for(&checkpoint.project_dir, checkpoint.worktree.as_deref());
    if !Path::new(&checkout).exists() {
        return Err(format!("Checkout not found: {checkout}"));
    }
    let commit = git_text(&checkout, &["rev-parse", &checkpoint.snapshot_ref])
        .map_err(|_| format!("Checkpoint object is gone: {}", checkpoint.snapshot_ref))?;

    // The restore is itself undoable: snapshot the current state first.
    let safety = create_checkpoint(
        app,
        &checkpoint.thread_id,
        &checkpoint.project_dir,
        checkpoint.worktree.clone(),
        checkpoint.session_id.clone(),
        Some(format!("Before restoring \"{}\"", checkpoint.label)),
    )?;

    let stats = restore_working_tree(&checkout, &commit)?;
    Ok(CheckpointRestoreResult {
        restored: stats.restored,
        removed: stats.removed,
        pre_restore_checkpoint_id: safety.id,
        head: checkpoint.head,
    })
}

fn delete_checkpoint(app: &AppHandle, checkpoint_id: &str) -> Result<(), String> {
    let checkpoint = checkpoint_by_id(app, checkpoint_id)?
        .ok_or_else(|| format!("Checkpoint not found: {checkpoint_id}"))?;
    // A hibernated run or an unsettled operation still references this
    // checkpoint. Deleting it would strand the recovery - refuse, do not clean
    // up silently.
    let conn = db_conn(app)?;
    if crate::agent::turn_claims::checkpoint_required_by_durable_run(&conn, checkpoint_id)? {
        return Err(
            "This checkpoint is required by an active or suspended run and cannot be deleted."
                .to_string(),
        );
    }
    let checkout = checkout_for(&checkpoint.project_dir, checkpoint.worktree.as_deref());
    // Refs are common to the repository, so the project checkout can detach a
    // ref even after the thread worktree was cleaned up.
    let ref_root = if Path::new(&checkout).exists() {
        checkout
    } else {
        checkpoint.project_dir.clone()
    };
    if Path::new(&ref_root).exists() {
        let _ = git_text(&ref_root, &["update-ref", "-d", &checkpoint.snapshot_ref]);
    }
    conn.execute(
        "DELETE FROM harness_thread_checkpoints WHERE id = ?1",
        params![checkpoint_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// The precise file/line delta between a checkpoint and the current checkout.
///
/// This is what the "go back to the last checkpoint" bar shows. It is a read:
/// nothing is restored until the user presses Restore. Untracked files are
/// included, because restoring the checkpoint is exactly what would remove them.
fn diff_since_checkpoint(app: &AppHandle, checkpoint_id: &str) -> Result<CheckpointDiff, String> {
    let checkpoint = checkpoint_by_id(app, checkpoint_id)?
        .ok_or_else(|| format!("Checkpoint not found: {checkpoint_id}"))?;
    let checkout = checkout_for(&checkpoint.project_dir, checkpoint.worktree.as_deref());
    if !Path::new(&checkout).exists() {
        return Err(format!("Checkout not found: {checkout}"));
    }

    let mut statuses: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    if let Ok(text) = git_text(
        &checkout,
        &["diff", "--name-status", &checkpoint.snapshot_ref],
    ) {
        for line in text.lines() {
            let mut parts = line.split('\t');
            let status = parts.next().unwrap_or("M");
            let path = parts.next().unwrap_or("");
            if !path.is_empty() {
                statuses.insert(
                    path.to_string(),
                    status.chars().next().unwrap_or('M').to_string(),
                );
            }
        }
    }

    let mut files: Vec<CheckpointDiffFile> = Vec::new();
    let mut numstat_paths: std::collections::HashSet<String> = std::collections::HashSet::new();
    let numstat = git_text(&checkout, &["diff", "--numstat", &checkpoint.snapshot_ref])?;
    for line in numstat.lines() {
        let mut parts = line.splitn(3, '\t');
        let add = parts.next().unwrap_or("-");
        let del = parts.next().unwrap_or("-");
        let path = parts.next().unwrap_or("");
        if path.is_empty() {
            continue;
        }
        numstat_paths.insert(path.to_string());
        let status = statuses
            .get(path)
            .cloned()
            .unwrap_or_else(|| "M".to_string());
        // A file that was tracked in the snapshot and is untracked now is not a
        // deletion: `git diff <ref>` cannot see the working-tree file, but the
        // untracked pass below will. Skip the false D and let that pass decide.
        if status == "D" {
            continue;
        }
        let binary = add == "-" || del == "-";
        files.push(CheckpointDiffFile {
            path: path.to_string(),
            status,
            additions: add.parse::<u32>().unwrap_or(0),
            deletions: del.parse::<u32>().unwrap_or(0),
            binary,
        });
    }

    // `git diff --numstat` does not list untracked files, but a restore removes
    // them. Count their lines so the bar tells the truth about what is at stake.
    if let Ok(untracked) = git_text(&checkout, &["ls-files", "--others", "--exclude-standard"]) {
        for path in untracked.lines().filter(|p| !p.trim().is_empty()) {
            // Already represented by the numstat pass: do not double-count.
            if numstat_paths.contains(path) {
                continue;
            }
            let bytes = fs::read(Path::new(&checkout).join(path)).unwrap_or_default();
            let binary = bytes.contains(&0);
            let additions = if binary {
                0
            } else {
                String::from_utf8_lossy(&bytes).lines().count() as u32
            };
            files.push(CheckpointDiffFile {
                path: path.to_string(),
                status: "A".to_string(),
                additions,
                deletions: 0,
                binary,
            });
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    let additions = files.iter().map(|f| f.additions).sum();
    let deletions = files.iter().map(|f| f.deletions).sum();
    Ok(CheckpointDiff {
        checkpoint_id: checkpoint.id,
        files,
        additions,
        deletions,
    })
}

#[tauri::command]
pub async fn harness_checkpoint_diff(
    app_handle: AppHandle,
    checkpoint_id: String,
) -> Result<CheckpointDiff, String> {
    tauri::async_runtime::spawn_blocking(move || diff_since_checkpoint(&app_handle, &checkpoint_id))
        .await
        .map_err(|e| format!("harness_checkpoint_diff join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_checkpoint_create(
    app_handle: AppHandle,
    thread_id: String,
    project_dir: String,
    worktree: Option<String>,
    session_id: Option<String>,
    label: Option<String>,
) -> Result<ThreadCheckpoint, String> {
    tauri::async_runtime::spawn_blocking(move || {
        create_checkpoint(
            &app_handle,
            &thread_id,
            &project_dir,
            worktree,
            session_id,
            label,
        )
    })
    .await
    .map_err(|e| format!("harness_checkpoint_create join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_checkpoint_list(
    app_handle: AppHandle,
    thread_id: String,
) -> Result<Vec<ThreadCheckpoint>, String> {
    tauri::async_runtime::spawn_blocking(move || checkpoints_for_thread(&app_handle, &thread_id))
        .await
        .map_err(|e| format!("harness_checkpoint_list join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_checkpoint_restore(
    app_handle: AppHandle,
    checkpoint_id: String,
) -> Result<CheckpointRestoreResult, String> {
    tauri::async_runtime::spawn_blocking(move || restore_checkpoint(&app_handle, &checkpoint_id))
        .await
        .map_err(|e| format!("harness_checkpoint_restore join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_checkpoint_delete(
    app_handle: AppHandle,
    checkpoint_id: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || delete_checkpoint(&app_handle, &checkpoint_id))
        .await
        .map_err(|e| format!("harness_checkpoint_delete join failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_git(dir: &str, args: &[&str]) {
        git_text(dir, args).unwrap();
    }

    #[test]
    fn snapshot_and_restore_round_trips_tracked_and_untracked_files() {
        let root =
            std::env::temp_dir().join(format!("haru-checkpoint-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let repo = root.to_string_lossy().to_string();
        run_git(&repo, &["init", "-q"]);
        run_git(&repo, &["config", "user.email", "test@haru.local"]);
        run_git(&repo, &["config", "user.name", "Haru Test"]);
        run_git(&repo, &["config", "core.autocrlf", "false"]);
        fs::write(root.join("tracked.txt"), "base\n").unwrap();
        fs::write(root.join("delete-me.txt"), "base\n").unwrap();
        run_git(&repo, &["add", "-A"]);
        run_git(&repo, &["commit", "-q", "-m", "base"]);

        fs::write(root.join("tracked.txt"), "checkpoint\n").unwrap();
        fs::write(root.join("untracked.txt"), "created before\n").unwrap();
        fs::remove_file(root.join("delete-me.txt")).unwrap();
        let snapshot = snapshot_working_tree(&repo, "checkpoint").unwrap();
        assert!(snapshot.changed_files >= 3);

        fs::write(root.join("later.txt"), "created after\n").unwrap();
        fs::write(root.join("untracked.txt"), "changed after\n").unwrap();
        fs::remove_file(root.join("tracked.txt")).unwrap();
        fs::write(root.join("delete-me.txt"), "recreated after\n").unwrap();

        let stats = restore_working_tree(&repo, &snapshot.commit).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("tracked.txt")).unwrap(),
            "checkpoint\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("untracked.txt")).unwrap(),
            "created before\n"
        );
        assert!(!root.join("later.txt").exists());
        assert!(!root.join("delete-me.txt").exists());
        assert!(stats.restored >= 2);
        assert!(stats.removed >= 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safe_join_rejects_traversal() {
        assert!(safe_join("/repo", "../outside.txt").is_err());
        assert!(safe_join("/repo", "nested/file.txt").is_ok());
    }
}
