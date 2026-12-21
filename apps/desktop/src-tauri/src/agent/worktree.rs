//! Per-thread git worktrees.
//!
//! A thread can run in its own checkout so two runs cannot overwrite each
//! other's files. The base project stays the agent's identity (DB, memory,
//! rail grouping); only tool execution and verification move to the worktree.
//!
//! The mapping is persisted in the global DB, not per project, because the
//! agent window is cross-project and needs to resolve a thread before its
//! first session row exists.

use rusqlite::params;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ThreadWorktree {
    pub thread_id: String,
    pub project_dir: String,
    pub worktree_dir: String,
    pub branch: String,
    pub base_ref: String,
    pub base_sha: String,
    pub created_at_ms: i64,
    pub exists: bool,
}

/// PRIVATE to this module: add a column to an older table. The mapping table
/// predates review, so a plain `CREATE TABLE IF NOT EXISTS` would leave
/// `base_ref`/`base_sha` missing on existing installs.
fn ensure_column(
    conn: &rusqlite::Connection,
    table: &str,
    col: &str,
    decl: &str,
) -> Result<(), String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| e.to_string())?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);
    if !cols.iter().any(|c| c == col) {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn db_conn() -> Result<crate::db::DbPooledConn, String> {
    let app = crate::agent::permission_store::app_handle()
        .ok_or_else(|| "HARU app handle not initialized".to_string())?;
    let conn = crate::db::get_global_db_connection(&app)?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS harness_thread_worktrees (
           thread_id TEXT PRIMARY KEY,
           project_dir TEXT NOT NULL,
           worktree_dir TEXT NOT NULL,
           branch TEXT NOT NULL,
           base_ref TEXT NOT NULL DEFAULT '',
           base_sha TEXT NOT NULL DEFAULT '',
           created_at_ms INTEGER NOT NULL
         )",
        [],
    )
    .map_err(|e| e.to_string())?;
    ensure_column(
        &conn,
        "harness_thread_worktrees",
        "base_ref",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    ensure_column(
        &conn,
        "harness_thread_worktrees",
        "base_sha",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    Ok(conn)
}

fn row_to_worktree(row: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadWorktree> {
    let worktree_dir: String = row.get(2)?;
    Ok(ThreadWorktree {
        thread_id: row.get(0)?,
        project_dir: row.get(1)?,
        exists: std::path::Path::new(&worktree_dir).is_dir(),
        worktree_dir,
        branch: row.get(3)?,
        base_ref: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        base_sha: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        created_at_ms: row.get(6)?,
    })
}

pub fn get(thread_id: &str) -> Option<ThreadWorktree> {
    let conn = db_conn().ok()?;
    let mut stmt = conn
        .prepare(
            "SELECT thread_id, project_dir, worktree_dir, branch, base_ref, base_sha, created_at_ms
             FROM harness_thread_worktrees WHERE thread_id = ?1",
        )
        .ok()?;
    let mut rows = stmt.query_map(params![thread_id], row_to_worktree).ok()?;
    match rows.next() {
        Some(Ok(row)) => Some(row),
        _ => None,
    }
}

fn list_rows(project_dir: Option<&str>) -> Vec<ThreadWorktree> {
    let Ok(conn) = db_conn() else {
        return Vec::new();
    };
    let sql = match project_dir {
        Some(_) => {
            "SELECT thread_id, project_dir, worktree_dir, branch, base_ref, base_sha, created_at_ms
             FROM harness_thread_worktrees WHERE project_dir = ?1
             ORDER BY created_at_ms DESC"
        }
        None => {
            "SELECT thread_id, project_dir, worktree_dir, branch, base_ref, base_sha, created_at_ms
             FROM harness_thread_worktrees ORDER BY created_at_ms DESC"
        }
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let mapped = match project_dir {
        Some(dir) => stmt.query_map(params![dir], row_to_worktree),
        None => stmt.query_map([], row_to_worktree),
    };
    match mapped {
        Ok(rows) => rows.filter_map(Result::ok).collect(),
        Err(_) => Vec::new(),
    }
}

fn upsert(row: &ThreadWorktree) -> Result<(), String> {
    let conn = db_conn()?;
    conn.execute(
        "INSERT INTO harness_thread_worktrees
           (thread_id, project_dir, worktree_dir, branch, base_ref, base_sha, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(thread_id) DO UPDATE SET
           project_dir = excluded.project_dir,
           worktree_dir = excluded.worktree_dir,
           branch = excluded.branch,
           base_ref = excluded.base_ref,
           base_sha = excluded.base_sha,
           created_at_ms = excluded.created_at_ms",
        params![
            row.thread_id,
            row.project_dir,
            row.worktree_dir,
            row.branch,
            row.base_ref,
            row.base_sha,
            row.created_at_ms
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn delete(thread_id: &str) -> Result<(), String> {
    let conn = db_conn()?;
    conn.execute(
        "DELETE FROM harness_thread_worktrees WHERE thread_id = ?1",
        params![thread_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn run_git(dir: &str, args: &[&str]) -> Result<String, String> {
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

fn sanitize(input: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= max {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

fn app_worktree_root() -> Result<std::path::PathBuf, String> {
    use tauri::Manager;
    let app = crate::agent::permission_store::app_handle()
        .ok_or_else(|| "HARU app handle not initialized".to_string())?;
    let base = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app data dir unavailable: {e}"))?;
    let root = base.join("worktrees");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    Ok(root)
}

/// Share dependency directories that git deliberately does not check out.
/// Without this a fresh worktree has no `node_modules`, so `npx tsc`/vitest
/// either download a tool or fail before the review checks start.
fn link_shared_dependency_dirs(project_dir: &str, worktree: &std::path::Path) {
    let repo = run_git(project_dir, &["rev-parse", "--show-toplevel"]).unwrap_or_default();
    for name in ["node_modules", ".venv", "venv"] {
        let mut candidates = vec![std::path::Path::new(project_dir).join(name)];
        if !repo.is_empty() {
            let repo_candidate = std::path::Path::new(&repo).join(name);
            if repo_candidate != candidates[0] {
                candidates.push(repo_candidate);
            }
        }
        let Some(source) = candidates.into_iter().find(|p| p.is_dir()) else {
            continue;
        };
        let target = worktree.join(name);
        if target.exists() {
            continue;
        }
        if link_dir(&source, &target).is_err() {
            tracing::warn!(
                "could not share {} into worktree {}; checks may need a local install",
                name,
                worktree.display()
            );
        }
    }
}

/// Unlink the shared dependency directories before the worktree is deleted.
/// A junction/symlink is removed with `remove_dir`, which removes the link
/// itself; a real installed directory is non-empty and stays until git removes
/// the rest of the worktree.
fn unlink_shared_dependency_dirs(worktree: &std::path::Path) {
    for name in ["node_modules", ".venv", "venv"] {
        let path = worktree.join(name);
        if path.exists() {
            #[cfg(windows)]
            {
                let _ = std::fs::remove_dir(&path);
            }
            #[cfg(not(windows))]
            {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

#[cfg(windows)]
fn link_dir(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    // Junction first: it works without Developer Mode or elevation. Fall back
    // to a real symlink for filesystems where junction creation is refused.
    let junction = crate::proc::hidden_cmd("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(target)
        .arg(source)
        .output();
    if let Ok(out) = junction {
        if out.status.success() {
            return Ok(());
        }
    }
    std::os::windows::fs::symlink_dir(source, target)
}

#[cfg(not(windows))]
fn link_dir(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, target)
}

fn branch_exists(repo: &str, branch: &str) -> bool {
    crate::git::git_command(repo)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadDiffFile {
    pub path: String,
    /// added | modified | deleted | renamed | copied
    pub status: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadDiff {
    pub thread_id: String,
    pub worktree_dir: String,
    pub branch: String,
    pub base_ref: String,
    pub base_sha: String,
    pub files: Vec<ThreadDiffFile>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadDiffPatch {
    pub path: String,
    pub patch: String,
    pub binary: bool,
    pub truncated: bool,
}

/// A pull-request body generated from the complete thread diff (not the
/// 300-file review projection), plus the commits and dirty-working-tree flag
/// that shaped it.
#[derive(Debug, Clone, Serialize)]
pub struct ThreadPrBody {
    pub body: String,
    pub file_count: usize,
    pub commit_count: usize,
    pub includes_uncommitted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergeConflictFile {
    pub path: String,
    pub regions: usize,
}

/// Result of merging or rebasing a thread branch into its base branch.
#[derive(Debug, Clone, Serialize)]
pub struct MergeBackResult {
    /// merged | conflicted
    pub status: String,
    pub strategy: String,
    pub branch: String,
    pub base_branch: String,
    pub conflicts: Vec<MergeConflictFile>,
    /// project | worktree
    pub conflict_location: Option<String>,
    pub worktree_removed: bool,
    pub branch_deleted: bool,
    pub head: Option<String>,
    pub warning: Option<String>,
}

fn status_word(raw: &str) -> String {
    match raw.chars().next().unwrap_or('M') {
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        _ => "modified",
    }
    .to_string()
}

fn resolve_base(row: &ThreadWorktree) -> String {
    if !row.base_sha.trim().is_empty() {
        return row.base_sha.clone();
    }
    // Older mappings predate base_sha. The merge-base of the project's current
    // HEAD and the thread branch is the commit the worktree forked from, even
    // if the project has advanced since. Fall back to the branch parent, then
    // HEAD, for unusual histories.
    let project_head = run_git(&row.project_dir, &["rev-parse", "HEAD"]).unwrap_or_default();
    if !project_head.is_empty() {
        if let Ok(base) = run_git(
            &row.worktree_dir,
            &["merge-base", &project_head, &row.branch],
        ) {
            if !base.is_empty() {
                return base;
            }
        }
    }
    let parent = format!("{}~1", row.branch);
    run_git(&row.worktree_dir, &["rev-parse", "--verify", &parent])
        .or_else(|_| run_git(&row.worktree_dir, &["rev-parse", "HEAD"]))
        .unwrap_or_default()
}

fn untracked_line_count(path: &std::path::Path) -> u64 {
    let Ok(bytes) = std::fs::read(path) else {
        return 0;
    };
    let text = String::from_utf8_lossy(&bytes);
    text.lines().count().max(1) as u64
}

fn is_shared_dependency_path(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or(path);
    matches!(
        first,
        "node_modules" | "target" | ".venv" | "venv" | "dist" | "build" | ".next"
    )
}

fn is_probably_binary(path: &std::path::Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 8000];
    let read = file.read(&mut head).unwrap_or(0);
    head[..read].contains(&0)
}

fn changed_files(row: &ThreadWorktree, base: &str) -> Vec<ThreadDiffFile> {
    let mut files: std::collections::HashMap<String, ThreadDiffFile> =
        std::collections::HashMap::new();

    let numstat = run_git(&row.worktree_dir, &["diff", "--numstat", base]).unwrap_or_default();
    let mut stats: std::collections::HashMap<String, (u64, u64)> = std::collections::HashMap::new();
    for line in numstat.lines() {
        let mut parts = line.splitn(3, '\t');
        let add = parts.next().unwrap_or("0").parse::<u64>().unwrap_or(0);
        let del = parts.next().unwrap_or("0").parse::<u64>().unwrap_or(0);
        let Some(path) = parts.next() else { continue };
        if !path.is_empty() {
            stats.insert(path.to_string(), (add, del));
        }
    }

    let name_status =
        run_git(&row.worktree_dir, &["diff", "--name-status", base]).unwrap_or_default();
    for line in name_status.lines() {
        let Some((status, rest)) = line.split_once('\t') else {
            continue;
        };
        // Rename/copy lines are `R100\told\tnew`; the new path is the subject.
        let path = rest.rsplit('\t').next().unwrap_or(rest).trim();
        if path.is_empty() {
            continue;
        }
        let (additions, deletions) = stats.get(path).copied().unwrap_or((0, 0));
        files.insert(
            path.to_string(),
            ThreadDiffFile {
                path: path.to_string(),
                status: status_word(status),
                additions,
                deletions,
            },
        );
    }

    let untracked = run_git(
        &row.worktree_dir,
        &["ls-files", "--others", "--exclude-standard"],
    )
    .unwrap_or_default();
    for path in untracked.lines().map(str::trim).filter(|p| !p.is_empty()) {
        if is_shared_dependency_path(path) {
            continue;
        }
        let full = std::path::Path::new(&row.worktree_dir).join(path);
        files
            .entry(path.to_string())
            .or_insert_with(|| ThreadDiffFile {
                path: path.to_string(),
                status: "added".to_string(),
                additions: untracked_line_count(&full),
                deletions: 0,
            });
    }

    let mut out: Vec<ThreadDiffFile> = files.into_values().collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn render_pr_body(
    title: &str,
    branch: &str,
    base_ref: &str,
    files: &[ThreadDiffFile],
    commits: &[String],
    includes_uncommitted: bool,
) -> String {
    let title = title.trim();
    let title = if title.is_empty() {
        "Haru thread changes"
    } else {
        title
    };
    let additions: u64 = files.iter().map(|f| f.additions).sum();
    let deletions: u64 = files.iter().map(|f| f.deletions).sum();

    let mut out = String::new();
    out.push_str("## Summary\n\n");
    out.push_str(title);
    out.push_str("\n\n");
    if files.is_empty() {
        out.push_str(&format!(
            "No changed files were found on `{branch}` against `{base_ref}`.\n"
        ));
    } else {
        out.push_str(&format!(
            "This thread changes **{} file{}** (+{additions}/-{deletions}) on `{branch}` against `{base_ref}`.\n",
            files.len(),
            if files.len() == 1 { "" } else { "s" }
        ));
        if includes_uncommitted {
            out.push_str("\nThe working tree also contains changes that are not committed yet.\n");
        }
    }

    if !files.is_empty() {
        out.push_str("\n## Changes\n");
        let groups = [
            ("added", "Added"),
            ("modified", "Modified"),
            ("deleted", "Deleted"),
            ("renamed", "Renamed"),
            ("copied", "Copied"),
        ];
        for (status, label) in groups {
            let group: Vec<&ThreadDiffFile> = files.iter().filter(|f| f.status == status).collect();
            if group.is_empty() {
                continue;
            }
            out.push_str(&format!("\n**{label}**\n"));
            for file in group {
                out.push_str(&format!(
                    "- `{}` (+{}/-{})\n",
                    file.path, file.additions, file.deletions
                ));
            }
        }
        // Unknown statuses are never dropped from the body.
        let rest: Vec<&ThreadDiffFile> = files
            .iter()
            .filter(|f| !groups.iter().any(|(status, _)| f.status == *status))
            .collect();
        if !rest.is_empty() {
            out.push_str("\n**Changed**\n");
            for file in rest {
                out.push_str(&format!(
                    "- `{}` (+{}/-{})\n",
                    file.path, file.additions, file.deletions
                ));
            }
        }
    }

    if !commits.is_empty() {
        out.push_str("\n## Commits\n");
        for commit in commits {
            out.push_str(&format!("- `{commit}`\n"));
        }
    }

    out.push_str(
        "\n## Test plan\n\n\
         - [ ] Review the changed files above.\n\
         - [ ] Run the repository checks from Review -> Checks.\n",
    );
    out.trim_end().to_string()
}

fn pr_body_inner(thread_id: &str, title: Option<String>) -> Result<ThreadPrBody, String> {
    let row = get(thread_id).ok_or_else(|| "this thread has no worktree".to_string())?;
    if !row.exists {
        return Err("this thread's worktree no longer exists".to_string());
    }
    let base = resolve_base(&row);
    // `changed_files` is the complete list; `diff_inner` is the 300-file UI
    // projection. The body must not inherit that review-only cap.
    let files = changed_files(&row, &base);
    let log = run_git(
        &row.worktree_dir,
        &["log", "--format=%h %s", &format!("{base}..HEAD")],
    )
    .unwrap_or_default();
    let commits: Vec<String> = log
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    let status = run_git(&row.worktree_dir, &["status", "--porcelain"]).unwrap_or_default();
    let includes_uncommitted = !status.trim().is_empty();
    let body = render_pr_body(
        title.as_deref().unwrap_or_default(),
        &row.branch,
        &row.base_ref,
        &files,
        &commits,
        includes_uncommitted,
    );
    Ok(ThreadPrBody {
        body,
        file_count: files.len(),
        commit_count: commits.len(),
        includes_uncommitted,
    })
}

fn diff_inner(thread_id: &str) -> Result<ThreadDiff, String> {
    let row = get(thread_id).ok_or_else(|| "this thread has no worktree".to_string())?;
    if !row.exists {
        return Err("this thread's worktree no longer exists".to_string());
    }
    let base = resolve_base(&row);
    let files = changed_files(&row, &base);
    let truncated = files.len() > 300;
    Ok(ThreadDiff {
        thread_id: row.thread_id,
        worktree_dir: row.worktree_dir,
        branch: row.branch,
        base_ref: row.base_ref,
        base_sha: base,
        files: files.into_iter().take(300).collect(),
        truncated,
    })
}

fn patch_inner(thread_id: &str, path: &str) -> Result<ThreadDiffPatch, String> {
    let row = get(thread_id).ok_or_else(|| "this thread has no worktree".to_string())?;
    if !row.exists {
        return Err("this thread's worktree no longer exists".to_string());
    }
    let base = resolve_base(&row);
    let files = changed_files(&row, &base);
    if !files.iter().any(|f| f.path == path) {
        return Err("file is not part of this thread's changes".to_string());
    }

    let full = std::path::Path::new(&row.worktree_dir).join(path);
    let untracked = run_git(
        &row.worktree_dir,
        &["ls-files", "--others", "--exclude-standard", "--", path],
    )
    .unwrap_or_default();
    let mut patch = if !untracked.trim().is_empty() {
        if is_probably_binary(&full) {
            return Ok(ThreadDiffPatch {
                path: path.to_string(),
                patch: format!("Binary file: {path}"),
                binary: true,
                truncated: false,
            });
        }
        let bytes = std::fs::read(&full).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let mut out = format!(
            "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n",
            lines.len().max(1)
        );
        for line in &lines {
            out.push('+');
            out.push_str(line);
            out.push('\n');
        }
        out
    } else {
        run_git(
            &row.worktree_dir,
            &["diff", "--no-color", &base, "--", path],
        )?
    };

    let binary = patch.contains("Binary files") || is_probably_binary(&full);
    let truncated = patch.len() > 400_000;
    if truncated {
        patch.truncate(400_000);
        patch.push_str("\n... diff truncated ...\n");
    }
    Ok(ThreadDiffPatch {
        path: path.to_string(),
        patch,
        binary,
        truncated,
    })
}

fn create_inner(
    thread_id: &str,
    project_dir: &str,
    base_ref: Option<&str>,
) -> Result<ThreadWorktree, String> {
    let thread_id = thread_id.trim();
    let project_dir = project_dir.trim();
    if thread_id.is_empty() {
        return Err("thread id must not be empty".to_string());
    }
    if project_dir.is_empty() {
        return Err("project directory must not be empty".to_string());
    }
    if !crate::projects::is_trusted(project_dir) {
        return Err("workspace is not trusted; trust it before creating a worktree".to_string());
    }

    if let Some(existing) = get(thread_id) {
        if existing.exists {
            return Ok(existing);
        }
        // A stale row points at a directory the user deleted. Drop it and
        // recreate below rather than handing tools a missing root.
        let _ = delete(thread_id);
    }

    let repo = run_git(project_dir, &["rev-parse", "--show-toplevel"])?;
    let project_name = std::path::Path::new(&repo)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| sanitize(s, 28))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "project".to_string());
    let short = sanitize(thread_id, 12);
    let short = if short.is_empty() {
        format!("{}", chrono::Utc::now().timestamp_millis() % 1_000_000)
    } else {
        short
    };
    let root = app_worktree_root()?;
    let mut worktree_dir = root.join(format!("{project_name}-{short}"));
    let mut suffix = 2u32;
    while worktree_dir.exists() {
        worktree_dir = root.join(format!("{project_name}-{short}-{suffix}"));
        suffix += 1;
        if suffix > 20 {
            return Err("could not choose an unused worktree path".to_string());
        }
    }
    let worktree_dir = worktree_dir
        .to_str()
        .ok_or_else(|| "worktree path is not valid UTF-8".to_string())?
        .to_string();

    let base = base_ref.unwrap_or("HEAD");
    if base.starts_with('-') {
        return Err("base ref must not start with '-'".to_string());
    }
    let base_sha = run_git(&repo, &["rev-parse", base])?;

    // A branch name is scoped to the thread so every run in the thread shares
    // one checkout and one branch.
    let mut branch = format!("haru/{short}");
    for attempt in 0..8 {
        let args: Vec<&str> = if branch_exists(&repo, &branch) {
            vec!["worktree", "add", worktree_dir.as_str(), branch.as_str()]
        } else {
            vec![
                "worktree",
                "add",
                "-b",
                branch.as_str(),
                worktree_dir.as_str(),
                base,
            ]
        };
        match run_git(&repo, &args) {
            Ok(_) => break,
            Err(e) if attempt == 7 => {
                let _ = std::fs::remove_dir_all(&worktree_dir);
                return Err(format!("git worktree add failed: {e}"));
            }
            Err(_) => {
                branch = format!("haru/{short}-{}", attempt + 2);
            }
        }
    }

    link_shared_dependency_dirs(project_dir, std::path::Path::new(&worktree_dir));

    let row = ThreadWorktree {
        thread_id: thread_id.to_string(),
        project_dir: project_dir.to_string(),
        worktree_dir,
        branch,
        base_ref: base.to_string(),
        base_sha,
        created_at_ms: chrono::Utc::now().timestamp_millis(),
        exists: true,
    };
    if let Err(e) = upsert(&row) {
        // Keep the filesystem and the mapping in sync: a mapping that cannot
        // be recorded must not leave an invisible branch behind.
        let _ = run_git(
            &row.project_dir,
            &["worktree", "remove", "--force", row.worktree_dir.as_str()],
        );
        return Err(e);
    }
    Ok(row)
}

/// Create (or return) the isolated checkout for a thread.
#[tauri::command]
pub async fn harness_worktree_create(
    thread_id: String,
    project_dir: String,
    base_ref: Option<String>,
) -> Result<ThreadWorktree, String> {
    tauri::async_runtime::spawn_blocking(move || {
        create_inner(&thread_id, &project_dir, base_ref.as_deref())
    })
    .await
    .map_err(|e| format!("harness_worktree_create join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_worktree_get(thread_id: String) -> Result<Option<ThreadWorktree>, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(get(&thread_id)))
        .await
        .map_err(|e| format!("harness_worktree_get join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_worktree_list(
    project_dir: Option<String>,
) -> Result<Vec<ThreadWorktree>, String> {
    tauri::async_runtime::spawn_blocking(move || Ok(list_rows(project_dir.as_deref())))
        .await
        .map_err(|e| format!("harness_worktree_list join failed: {e}"))?
}

/// Remove the checkout and its mapping. The branch is kept so committed work
/// is never discarded; `force` is for a dirty or already-missing checkout.
#[tauri::command]
pub async fn harness_worktree_remove(thread_id: String, force: Option<bool>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(row) = get(&thread_id) else {
            return Ok(());
        };
        if row.exists {
            let mut args = vec!["worktree", "remove"];
            if force.unwrap_or(false) {
                args.push("--force");
            }
            args.push(row.worktree_dir.as_str());
            if let Err(e) = run_git(&row.project_dir, &args) {
                if !force.unwrap_or(false) {
                    return Err(format!(
                        "worktree is not clean; retry with force to remove it: {e}"
                    ));
                }
                let _ = std::fs::remove_dir_all(&row.worktree_dir);
            }
        }
        let _ = run_git(&row.project_dir, &["worktree", "prune"]);
        delete(&thread_id)
    })
    .await
    .map_err(|e| format!("harness_worktree_remove join failed: {e}"))?
}

fn conflict_files(dir: &str) -> Vec<MergeConflictFile> {
    crate::git::conflicts::scan(dir)
        .map(|report| {
            report
                .files
                .into_iter()
                .map(|file| MergeConflictFile {
                    path: file.path,
                    regions: file.region_count,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn ensure_clean(dir: &str, label: &str) -> Result<(), String> {
    let status = run_git(dir, &["status", "--porcelain"])?;
    if status.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{label} has uncommitted changes; commit or discard them before merging"
        ))
    }
}

fn finish_merge_cleanup(
    row: &ThreadWorktree,
    thread_id: &str,
    cleanup: bool,
    delete_branch: bool,
) -> (Option<String>, bool, bool) {
    let mut warning: Option<String> = None;
    let mut worktree_removed = false;
    let mut branch_deleted = false;
    if cleanup {
        unlink_shared_dependency_dirs(std::path::Path::new(&row.worktree_dir));
        match run_git(
            &row.project_dir,
            &["worktree", "remove", "--force", row.worktree_dir.as_str()],
        ) {
            Ok(_) => {
                worktree_removed = true;
                if let Err(e) = delete(thread_id) {
                    warning = Some(format!("worktree removed but mapping cleanup failed: {e}"));
                }
                if delete_branch {
                    match run_git(&row.project_dir, &["branch", "-d", row.branch.as_str()]) {
                        Ok(_) => branch_deleted = true,
                        Err(e) => {
                            warning = Some(format!(
                                "worktree removed, but branch '{}' was kept: {e}",
                                row.branch
                            ));
                        }
                    }
                }
            }
            Err(e) => {
                warning = Some(format!("merge succeeded, but the worktree was kept: {e}"));
            }
        }
    } else if delete_branch {
        warning =
            Some("merge succeeded; branch kept because worktree cleanup was disabled".to_string());
    }
    (
        warning.filter(|w| !w.trim().is_empty()),
        worktree_removed,
        branch_deleted,
    )
}

fn merge_back_inner(
    thread_id: &str,
    base_branch: &str,
    strategy: &str,
    cleanup: bool,
    delete_branch: bool,
) -> Result<MergeBackResult, String> {
    let row = get(thread_id).ok_or_else(|| "this thread has no worktree".to_string())?;
    if !row.exists {
        return Err("this thread's worktree no longer exists".to_string());
    }
    let base_branch = base_branch.trim();
    if base_branch.is_empty() {
        return Err("base branch is required".to_string());
    }
    if base_branch.starts_with('-') {
        return Err("base branch must not start with '-'".to_string());
    }
    if !branch_exists(&row.project_dir, base_branch) {
        return Err(format!("base branch '{base_branch}' does not exist"));
    }
    if !matches!(strategy, "merge" | "rebase") {
        return Err("strategy must be 'merge' or 'rebase'".to_string());
    }

    ensure_clean(&row.worktree_dir, "The thread worktree")?;
    ensure_clean(&row.project_dir, "The project checkout")?;

    let current = run_git(&row.project_dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if current == "HEAD" {
        return Err(
            "The project checkout is on a detached HEAD; check out the base branch first"
                .to_string(),
        );
    }
    if current != base_branch {
        run_git(&row.project_dir, &["checkout", base_branch])?;
    }

    if strategy == "rebase" {
        let wt_branch = run_git(&row.worktree_dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        if wt_branch != row.branch {
            return Err(format!(
                "worktree is on '{wt_branch}', expected '{}'",
                row.branch
            ));
        }
        match run_git(&row.worktree_dir, &["rebase", base_branch]) {
            Ok(_) => {
                // The rebase moved the thread branch on top of base. Fast-forward
                // the base checkout to it.
                run_git(&row.project_dir, &["merge", "--ff-only", &row.branch])?;
            }
            Err(e) => {
                let conflicts = conflict_files(&row.worktree_dir);
                if conflicts.is_empty() {
                    return Err(format!("rebase failed: {e}"));
                }
                return Ok(MergeBackResult {
                    status: "conflicted".to_string(),
                    strategy: strategy.to_string(),
                    branch: row.branch.clone(),
                    base_branch: base_branch.to_string(),
                    conflicts,
                    conflict_location: Some("worktree".to_string()),
                    worktree_removed: false,
                    branch_deleted: false,
                    head: None,
                    warning: Some(
                        "Branch and worktree preserved. Resolve and continue the rebase from the IDE/terminal, or abort."
                            .to_string(),
                    ),
                });
            }
        }
    } else {
        match run_git(
            &row.project_dir,
            &["merge", "--no-ff", "--no-edit", &row.branch],
        ) {
            Ok(_) => {}
            Err(e) => {
                let conflicts = conflict_files(&row.project_dir);
                if conflicts.is_empty() {
                    return Err(format!("merge failed: {e}"));
                }
                return Ok(MergeBackResult {
                    status: "conflicted".to_string(),
                    strategy: strategy.to_string(),
                    branch: row.branch.clone(),
                    base_branch: base_branch.to_string(),
                    conflicts,
                    conflict_location: Some("project".to_string()),
                    worktree_removed: false,
                    branch_deleted: false,
                    head: None,
                    warning: Some(
                        "Branch and worktree preserved. Resolve the conflicts in the project checkout and commit, or abort."
                            .to_string(),
                    ),
                });
            }
        }
    }

    let head = run_git(&row.project_dir, &["rev-parse", "HEAD"]).ok();
    let (warning, worktree_removed, branch_deleted) =
        finish_merge_cleanup(&row, thread_id, cleanup, delete_branch);

    Ok(MergeBackResult {
        status: "merged".to_string(),
        strategy: strategy.to_string(),
        branch: row.branch,
        base_branch: base_branch.to_string(),
        conflicts: Vec::new(),
        conflict_location: None,
        worktree_removed,
        branch_deleted,
        head,
        warning,
    })
}

fn abort_merge_inner(thread_id: &str, strategy: &str) -> Result<(), String> {
    let row = get(thread_id).ok_or_else(|| "this thread has no worktree".to_string())?;
    let result = if strategy == "rebase" {
        run_git(&row.worktree_dir, &["rebase", "--abort"])
    } else {
        run_git(&row.project_dir, &["merge", "--abort"])
    };
    match result {
        Ok(_) => Ok(()),
        Err(e) => {
            let lower = e.to_lowercase();
            if lower.contains("no rebase in progress")
                || lower.contains("no merge in progress")
                || lower.contains("there is no merge")
            {
                Ok(())
            } else {
                Err(e)
            }
        }
    }
}

fn unmerged_paths(dir: &str) -> Result<usize, String> {
    let out = run_git(dir, &["diff", "--name-only", "--diff-filter=U"])?;
    Ok(out.lines().filter(|l| !l.trim().is_empty()).count())
}

fn merge_in_progress(dir: &str) -> bool {
    run_git(dir, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).is_ok()
}

fn rebase_in_progress(dir: &str) -> bool {
    for name in ["rebase-merge", "rebase-apply"] {
        let Ok(relative) = run_git(dir, &["rev-parse", "--git-path", name]) else {
            continue;
        };
        let path = std::path::Path::new(&relative);
        let full = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::path::Path::new(dir).join(path)
        };
        if full.exists() {
            return true;
        }
    }
    false
}

fn continue_merge_inner(
    thread_id: &str,
    base_branch: &str,
    strategy: &str,
    cleanup: bool,
    delete_branch: bool,
) -> Result<MergeBackResult, String> {
    let row = get(thread_id).ok_or_else(|| "this thread has no worktree".to_string())?;
    if !row.exists {
        return Err("this thread's worktree no longer exists".to_string());
    }
    if !matches!(strategy, "merge" | "rebase") {
        return Err("strategy must be 'merge' or 'rebase'".to_string());
    }
    let base_branch = base_branch.trim();

    if strategy == "rebase" {
        if !rebase_in_progress(&row.worktree_dir) {
            return Err("No rebase is in progress for this worktree".to_string());
        }
        if unmerged_paths(&row.worktree_dir)? > 0 {
            return Err(
                "Resolve and stage the remaining conflicts before continuing the rebase"
                    .to_string(),
            );
        }
        match run_git(
            &row.worktree_dir,
            &["-c", "core.editor=true", "rebase", "--continue"],
        ) {
            Ok(_) => {}
            Err(e) => {
                let conflicts = conflict_files(&row.worktree_dir);
                if conflicts.is_empty() {
                    return Err(format!("rebase --continue failed: {e}"));
                }
                return Ok(MergeBackResult {
                    status: "conflicted".to_string(),
                    strategy: strategy.to_string(),
                    branch: row.branch.clone(),
                    base_branch: base_branch.to_string(),
                    conflicts,
                    conflict_location: Some("worktree".to_string()),
                    worktree_removed: false,
                    branch_deleted: false,
                    head: None,
                    warning: Some(
                        "Another commit conflicted. Resolve and stage it, then continue again, or abort."
                            .to_string(),
                    ),
                });
            }
        }
        if base_branch.is_empty() {
            return Err("base branch is required to finish a rebase".to_string());
        }
        if !branch_exists(&row.project_dir, base_branch) {
            return Err(format!("base branch '{base_branch}' does not exist"));
        }
        let current = run_git(&row.project_dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        ensure_clean(&row.project_dir, "The project checkout")?;
        if current != base_branch {
            run_git(&row.project_dir, &["checkout", base_branch])?;
        }
        run_git(&row.project_dir, &["merge", "--ff-only", &row.branch])?;
    } else {
        if !merge_in_progress(&row.project_dir) {
            return Err("No merge is in progress in the project checkout".to_string());
        }
        if unmerged_paths(&row.project_dir)? > 0 {
            return Err(
                "Resolve and stage the remaining conflicts before continuing the merge".to_string(),
            );
        }
        match run_git(
            &row.project_dir,
            &["-c", "core.editor=true", "merge", "--continue"],
        ) {
            Ok(_) => {}
            Err(e) => {
                let conflicts = conflict_files(&row.project_dir);
                if conflicts.is_empty() {
                    return Err(format!("merge --continue failed: {e}"));
                }
                return Ok(MergeBackResult {
                    status: "conflicted".to_string(),
                    strategy: strategy.to_string(),
                    branch: row.branch.clone(),
                    base_branch: base_branch.to_string(),
                    conflicts,
                    conflict_location: Some("project".to_string()),
                    worktree_removed: false,
                    branch_deleted: false,
                    head: None,
                    warning: Some(
                        "Conflicts are still open. Resolve and stage them, then continue again, or abort."
                            .to_string(),
                    ),
                });
            }
        }
    }

    let head = run_git(&row.project_dir, &["rev-parse", "HEAD"]).ok();
    let display_base = if base_branch.is_empty() {
        run_git(&row.project_dir, &["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap_or_else(|_| "base".to_string())
    } else {
        base_branch.to_string()
    };
    let (warning, worktree_removed, branch_deleted) =
        finish_merge_cleanup(&row, thread_id, cleanup, delete_branch);
    Ok(MergeBackResult {
        status: "merged".to_string(),
        strategy: strategy.to_string(),
        branch: row.branch,
        base_branch: display_base,
        conflicts: Vec::new(),
        conflict_location: None,
        worktree_removed,
        branch_deleted,
        head,
        warning,
    })
}

///
/// On conflict the branch and worktree are preserved and the conflict files are
/// returned. On success, a clean worktree is removed (when `cleanup` is set)
/// and the merged branch is deleted only after `git branch -d` agrees it is
/// safe. A failed cleanup never turns a successful merge into a failure.
#[tauri::command]
pub async fn harness_worktree_merge_back(
    thread_id: String,
    base_branch: String,
    strategy: Option<String>,
    cleanup: Option<bool>,
    delete_branch: Option<bool>,
) -> Result<MergeBackResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        merge_back_inner(
            &thread_id,
            &base_branch,
            strategy.as_deref().unwrap_or("merge"),
            cleanup.unwrap_or(true),
            delete_branch.unwrap_or(true),
        )
    })
    .await
    .map_err(|e| format!("harness_worktree_merge_back join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_worktree_continue_merge(
    thread_id: String,
    base_branch: Option<String>,
    strategy: Option<String>,
    cleanup: Option<bool>,
    delete_branch: Option<bool>,
) -> Result<MergeBackResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        continue_merge_inner(
            &thread_id,
            base_branch.as_deref().unwrap_or(""),
            strategy.as_deref().unwrap_or("merge"),
            cleanup.unwrap_or(true),
            delete_branch.unwrap_or(true),
        )
    })
    .await
    .map_err(|e| format!("harness_worktree_continue_merge join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_worktree_abort_merge(
    thread_id: String,
    strategy: Option<String>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        abort_merge_inner(&thread_id, strategy.as_deref().unwrap_or("merge"))
    })
    .await
    .map_err(|e| format!("harness_worktree_abort_merge join failed: {e}"))?
}

/// Diff for review: base commit → current worktree (committed + uncommitted).
#[tauri::command]
pub async fn harness_thread_diff(thread_id: String) -> Result<ThreadDiff, String> {
    tauri::async_runtime::spawn_blocking(move || diff_inner(&thread_id))
        .await
        .map_err(|e| format!("harness_thread_diff join failed: {e}"))?
}

#[tauri::command]
pub async fn harness_thread_diff_file(
    thread_id: String,
    path: String,
) -> Result<ThreadDiffPatch, String> {
    tauri::async_runtime::spawn_blocking(move || patch_inner(&thread_id, &path))
        .await
        .map_err(|e| format!("harness_thread_diff_file join failed: {e}"))?
}

/// Build a PR description from the complete thread diff (all files, including
/// untracked), commits, and dirty-working-tree state.
#[tauri::command]
pub async fn harness_thread_pr_body(
    thread_id: String,
    title: Option<String>,
) -> Result<ThreadPrBody, String> {
    tauri::async_runtime::spawn_blocking(move || pr_body_inner(&thread_id, title))
        .await
        .map_err(|e| format!("harness_thread_pr_body join failed: {e}"))?
}

/// Run the repository's build/typecheck/test checks in the thread's checkout.
/// `profile` is build (default), test, full, or syntax.
#[tauri::command]
pub async fn harness_review_checks(
    thread_id: String,
    project_dir: String,
    profile: Option<String>,
) -> Result<crate::validator::ValidationResult, String> {
    use crate::validator::ValidationProfile;
    let dir = get(&thread_id)
        .filter(|row| row.exists)
        .map(|row| row.worktree_dir)
        .unwrap_or(project_dir);
    let profile = match profile.as_deref().unwrap_or("build") {
        "full" => ValidationProfile::Full,
        "test" => ValidationProfile::Test,
        "syntax" => ValidationProfile::Syntax,
        _ => ValidationProfile::Build,
    };
    tauri::async_runtime::spawn_blocking(move || {
        crate::validator::run_full_verification(&dir, profile)
    })
    .await
    .map_err(|e| format!("harness_review_checks join failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_makes_git_safe_components() {
        assert_eq!(sanitize("My Project/ü", 24), "my-project");
        assert_eq!(sanitize("  --  ", 24), "");
        assert!(sanitize(&"a".repeat(80), 12).len() <= 12);
    }

    #[test]
    fn sanitize_never_ends_with_a_separator() {
        assert_eq!(sanitize("project!!!", 20), "project");
    }

    #[test]
    fn diff_statuses_are_human_readable() {
        assert_eq!(status_word("M"), "modified");
        assert_eq!(status_word("A"), "added");
        assert_eq!(status_word("D"), "deleted");
        assert_eq!(status_word("R100"), "renamed");
    }

    #[test]
    fn merge_progress_detection_sees_conflicts_until_abort() {
        let root =
            std::env::temp_dir().join(format!("haru-worktree-progress-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let repo = root.to_string_lossy().to_string();
        run_git(&repo, &["init", "-q"]).unwrap();
        run_git(&repo, &["config", "user.email", "test@haru.local"]).unwrap();
        run_git(&repo, &["config", "user.name", "Haru Test"]).unwrap();
        std::fs::write(root.join("f.txt"), "base\n").unwrap();
        run_git(&repo, &["add", "f.txt"]).unwrap();
        run_git(&repo, &["commit", "-q", "-m", "base"]).unwrap();
        let base = run_git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap();
        run_git(&repo, &["checkout", "-q", "-b", "haru/progress"]).unwrap();
        std::fs::write(root.join("f.txt"), "thread\n").unwrap();
        run_git(&repo, &["commit", "-q", "-am", "thread"]).unwrap();
        run_git(&repo, &["checkout", "-q", &base]).unwrap();
        std::fs::write(root.join("f.txt"), "main\n").unwrap();
        run_git(&repo, &["commit", "-q", "-am", "main"]).unwrap();
        assert!(run_git(&repo, &["merge", "--no-ff", "--no-edit", "haru/progress"]).is_err());
        assert!(merge_in_progress(&repo));
        assert_eq!(unmerged_paths(&repo).unwrap(), 1);
        run_git(&repo, &["merge", "--abort"]).unwrap();
        assert!(!merge_in_progress(&repo));
        assert_eq!(unmerged_paths(&repo).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn conflict_scan_reports_the_merge_conflict() {
        let root =
            std::env::temp_dir().join(format!("haru-worktree-merge-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let repo = root.to_string_lossy().to_string();
        run_git(&repo, &["init", "-q"]).unwrap();
        run_git(&repo, &["config", "user.email", "test@haru.local"]).unwrap();
        run_git(&repo, &["config", "user.name", "Haru Test"]).unwrap();
        std::fs::write(root.join("f.txt"), "base\n").unwrap();
        run_git(&repo, &["add", "f.txt"]).unwrap();
        run_git(&repo, &["commit", "-q", "-m", "base"]).unwrap();
        let base_branch = run_git(&repo, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap();
        run_git(&repo, &["checkout", "-q", "-b", "haru/test"]).unwrap();
        std::fs::write(root.join("f.txt"), "thread\n").unwrap();
        run_git(&repo, &["commit", "-q", "-am", "thread"]).unwrap();
        run_git(&repo, &["checkout", "-q", &base_branch]).unwrap();
        std::fs::write(root.join("f.txt"), "main\n").unwrap();
        run_git(&repo, &["commit", "-q", "-am", "main"]).unwrap();
        assert!(run_git(&repo, &["merge", "--no-ff", "--no-edit", "haru/test"]).is_err());

        let conflicts = conflict_files(&repo);
        assert!(
            conflicts.iter().any(|f| f.path == "f.txt"),
            "conflicts: {conflicts:?}"
        );
        assert!(conflicts.iter().any(|f| f.regions > 0));
        let _ = run_git(&repo, &["merge", "--abort"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn changed_files_lists_modified_and_untracked_paths() {
        let root =
            std::env::temp_dir().join(format!("haru-worktree-diff-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let repo = root.to_string_lossy().to_string();
        run_git(&repo, &["init", "-q"]).unwrap();
        run_git(&repo, &["config", "user.email", "test@haru.local"]).unwrap();
        run_git(&repo, &["config", "user.name", "Haru Test"]).unwrap();
        std::fs::write(root.join("README.md"), "one\n").unwrap();
        run_git(&repo, &["add", "README.md"]).unwrap();
        run_git(&repo, &["commit", "-q", "-m", "init"]).unwrap();
        let base = run_git(&repo, &["rev-parse", "HEAD"]).unwrap();

        std::fs::write(root.join("README.md"), "one\ntwo\n").unwrap();
        std::fs::write(root.join("new.txt"), "a\nb\n").unwrap();

        let row = ThreadWorktree {
            thread_id: "thread-test".to_string(),
            project_dir: repo.clone(),
            worktree_dir: repo.clone(),
            branch: "haru/test".to_string(),
            base_ref: "HEAD".to_string(),
            base_sha: base.clone(),
            created_at_ms: 0,
            exists: true,
        };
        let files = changed_files(&row, &base);
        let readme = files.iter().find(|f| f.path == "README.md").unwrap();
        assert_eq!(readme.status, "modified");
        let new_file = files.iter().find(|f| f.path == "new.txt").unwrap();
        assert_eq!(new_file.status, "added");
        assert_eq!(new_file.additions, 2);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pr_body_groups_every_changed_file_and_lists_commits() {
        let files = vec![
            ThreadDiffFile {
                path: "src/new.rs".to_string(),
                status: "added".to_string(),
                additions: 12,
                deletions: 0,
            },
            ThreadDiffFile {
                path: "src/edit.rs".to_string(),
                status: "modified".to_string(),
                additions: 3,
                deletions: 2,
            },
            ThreadDiffFile {
                path: "old.txt".to_string(),
                status: "deleted".to_string(),
                additions: 0,
                deletions: 9,
            },
            ThreadDiffFile {
                path: "odd.bin".to_string(),
                status: "unmerged".to_string(),
                additions: 1,
                deletions: 1,
            },
        ];
        let body = render_pr_body(
            "Ship the feature",
            "haru/thread",
            "main",
            &files,
            &["abc1234 add the feature".to_string()],
            true,
        );
        assert!(body.contains("Ship the feature"));
        assert!(body.contains("**4 files** (+16/-12)"));
        assert!(body.contains("**Added**\n- `src/new.rs`"));
        assert!(body.contains("**Modified**\n- `src/edit.rs`"));
        assert!(body.contains("**Deleted**\n- `old.txt`"));
        assert!(body.contains("**Changed**\n- `odd.bin`"));
        assert!(body.contains("abc1234 add the feature"));
        assert!(body.contains("not committed yet"));
        let added_at = body.find("**Added**").unwrap();
        let modified_at = body.find("**Modified**").unwrap();
        let deleted_at = body.find("**Deleted**").unwrap();
        let changed_at = body.find("**Changed**").unwrap();
        assert!(added_at < modified_at && modified_at < deleted_at && deleted_at < changed_at);
    }

    #[test]
    fn pr_body_does_not_invent_sections_for_an_empty_diff() {
        let body = render_pr_body("Empty", "haru/empty", "main", &[], &[], false);
        assert!(body.contains("No changed files were found"));
        assert!(!body.contains("## Changes"));
        assert!(!body.contains("## Commits"));
    }
}
