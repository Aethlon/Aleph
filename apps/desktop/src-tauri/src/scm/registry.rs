//! Persistent tracked repository registry & multi-repo discovery service.
//!
//! Discovers Git repositories across:
//! - HARU's opened/registered workspace projects (`crate::projects::load_all`)
//! - User-authorized directories stored in `scm_authorized_roots`
//! - Manually added repository folders
//! - Nested Git repositories & monorepo sub-repositories
//! - Submodules (`.gitmodules` / `git2::Repository::submodules`)
//! - Linked Git worktrees (`git worktree list --porcelain`)
//!
//! Never fetches remote account repositories automatically; focuses strictly on
//! locally tracked or explicitly authorized directories.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{params, OptionalExtension};
use tauri::AppHandle;
use walkdir::WalkDir;

use crate::scm::types::{ScmDiscoveryResult, ScmProviderKind, ScmRepoKind, ScmRepository};

const MAX_DISCOVERY_DEPTH: usize = 4;
const SKIP_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".turbo",
    ".venv",
    "venv",
    "__pycache__",
    ".cargo",
    ".cache",
];

#[derive(Debug, Clone)]
pub struct TrackedRepoRow {
    pub id: String,
    pub path: String,
    pub canonical_key: String,
    pub name: String,
    pub parent_repo_path: Option<String>,
    pub kind: ScmRepoKind,
    pub pinned: bool,
    pub auto_discovered: bool,
    pub added_at_ms: i64,
}

fn db_conn() -> Result<crate::db::DbPooledConn, String> {
    let app = crate::agent::permission_store::app_handle()
        .ok_or_else(|| "HARU app handle not initialized".to_string())?;
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_tables(&conn)?;
    Ok(conn)
}

pub fn db_conn_with_app(app: &AppHandle) -> Result<crate::db::DbPooledConn, String> {
    let conn = crate::db::get_global_db_connection(app)?;
    ensure_tables(&conn)?;
    Ok(conn)
}

pub fn ensure_tables(conn: &rusqlite::Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scm_tracked_repos (
            id TEXT PRIMARY KEY,
            path TEXT NOT NULL,
            canonical_key TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            parent_repo_path TEXT,
            kind TEXT NOT NULL DEFAULT 'root',
            pinned INTEGER NOT NULL DEFAULT 0,
            auto_discovered INTEGER NOT NULL DEFAULT 1,
            added_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS scm_authorized_roots (
            canonical_key TEXT PRIMARY KEY,
            path TEXT NOT NULL,
            added_at_ms INTEGER NOT NULL
         );",
    )
    .map_err(|e| e.to_string())
}

pub fn normalize_repo_path(path: &Path) -> (String, String) {
    let stripped = crate::shell::strip_unc_prefix(path.to_path_buf());
    let resolved = std::fs::canonicalize(&stripped)
        .map(crate::shell::strip_unc_prefix)
        .unwrap_or(stripped);
    let display = resolved.to_string_lossy().to_string();
    #[cfg(windows)]
    let key = display
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    #[cfg(not(windows))]
    let key = display.trim_end_matches('/').to_string();
    (display, key)
}

fn parse_repo_kind(raw: &str) -> ScmRepoKind {
    match raw {
        "nested" => ScmRepoKind::Nested,
        "submodule" => ScmRepoKind::Submodule,
        "worktree" => ScmRepoKind::Worktree,
        "monorepo" => ScmRepoKind::Monorepo,
        _ => ScmRepoKind::Root,
    }
}

fn kind_as_str(kind: ScmRepoKind) -> &'static str {
    match kind {
        ScmRepoKind::Root => "root",
        ScmRepoKind::Nested => "nested",
        ScmRepoKind::Submodule => "submodule",
        ScmRepoKind::Worktree => "worktree",
        ScmRepoKind::Monorepo => "monorepo",
    }
}

pub fn detect_provider_from_remote(
    url: &str,
) -> (
    Option<ScmProviderKind>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let Some((host, owner, repo)) = crate::zed_git::remote::parse_remote_url(url) else {
        return (None, None, None, None);
    };
    let lower_host = host.to_ascii_lowercase();
    let kind = if lower_host.contains("github.com") {
        ScmProviderKind::Github
    } else if lower_host.contains("gitlab.com") {
        ScmProviderKind::Gitlab
    } else if lower_host.contains("origin")
        || lower_host.contains("vanta")
        || is_configured_origin_host(&lower_host)
    {
        ScmProviderKind::Origin
    } else if is_configured_github_host(&lower_host) {
        ScmProviderKind::Github
    } else {
        ScmProviderKind::Custom
    };
    (Some(kind), Some(host), Some(owner), Some(repo))
}

fn is_configured_origin_host(host: &str) -> bool {
    let Ok(conns) = crate::scm::credentials::list_connections() else {
        return false;
    };
    conns.iter().any(|c| {
        c.provider == ScmProviderKind::Origin
            && (c.host.eq_ignore_ascii_case(host) || c.base_url.to_ascii_lowercase().contains(host))
    })
}

fn is_configured_github_host(host: &str) -> bool {
    let Ok(conns) = crate::scm::credentials::list_connections() else {
        return false;
    };
    conns
        .iter()
        .any(|c| c.provider == ScmProviderKind::Github && c.host.eq_ignore_ascii_case(host))
}

/// Inspect a repository on disk using `git2` (fast, sub-30ms).
pub fn inspect_repo(row: &TrackedRepoRow) -> ScmRepository {
    let now = chrono::Utc::now().timestamp_millis();
    let mut dto = ScmRepository {
        id: row.id.clone(),
        path: row.path.clone(),
        name: row.name.clone(),
        parent_repo_path: row.parent_repo_path.clone(),
        kind: row.kind,
        pinned: row.pinned,
        auto_discovered: row.auto_discovered,
        branch: None,
        head_sha: None,
        ahead: 0,
        behind: 0,
        staged_count: 0,
        unstaged_count: 0,
        untracked_count: 0,
        conflicted_count: 0,
        clean: true,
        remote_name: None,
        remote_url: None,
        remote_connected: false,
        provider_kind: None,
        provider_host: None,
        provider_owner: None,
        provider_repo: None,
        last_synced_ms: now,
    };

    let Ok(repo) = git2::Repository::open(&row.path) else {
        return dto;
    };

    if let Ok(head) = repo.head() {
        if let Some(target) = head.target() {
            dto.head_sha = Some(target.to_string().chars().take(7).collect());
        }
        if head.is_branch() {
            dto.branch = head.shorthand().map(str::to_string);
            if let Some(branch_name) = dto.branch.as_deref() {
                if let Ok(local_branch) = repo.find_branch(branch_name, git2::BranchType::Local) {
                    if let Ok(upstream) = local_branch.upstream() {
                        if let (Some(local_oid), Some(up_oid)) =
                            (local_branch.get().target(), upstream.get().target())
                        {
                            if let Ok((ahead, behind)) = repo.graph_ahead_behind(local_oid, up_oid)
                            {
                                dto.ahead = ahead as u32;
                                dto.behind = behind as u32;
                            }
                        }
                    }
                }
            }
        } else {
            dto.branch = Some("HEAD (detached)".to_string());
        }
    }

    let mut status_opts = git2::StatusOptions::new();
    status_opts
        .show(git2::StatusShow::IndexAndWorkdir)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(false)
        .renames_index_to_workdir(false);

    if let Ok(statuses) = repo.statuses(Some(&mut status_opts)) {
        for entry in statuses.iter() {
            let st = entry.status();
            if st.is_conflicted() {
                dto.conflicted_count += 1;
                continue;
            }
            if st.intersects(
                git2::Status::INDEX_NEW
                    | git2::Status::INDEX_MODIFIED
                    | git2::Status::INDEX_DELETED
                    | git2::Status::INDEX_RENAMED
                    | git2::Status::INDEX_TYPECHANGE,
            ) {
                dto.staged_count += 1;
            }
            if st.is_wt_new() {
                dto.untracked_count += 1;
            } else if st.intersects(
                git2::Status::WT_MODIFIED
                    | git2::Status::WT_DELETED
                    | git2::Status::WT_RENAMED
                    | git2::Status::WT_TYPECHANGE,
            ) {
                dto.unstaged_count += 1;
            }
        }
    }

    dto.clean = dto.staged_count == 0
        && dto.unstaged_count == 0
        && dto.untracked_count == 0
        && dto.conflicted_count == 0;

    let remote_pref = ["origin", "upstream"];
    let remote_name = remote_pref
        .iter()
        .find(|n| repo.find_remote(n).is_ok())
        .map(|s| (*s).to_string())
        .or_else(|| {
            repo.remotes()
                .ok()
                .and_then(|r| r.get(0).map(str::to_string))
        });

    if let Some(ref rname) = remote_name {
        if let Ok(remote) = repo.find_remote(rname) {
            dto.remote_name = Some(rname.clone());
            if let Some(url) = remote.url() {
                dto.remote_url = Some(url.to_string());
                let (pk, host, owner, repo_name) = detect_provider_from_remote(url);
                dto.provider_kind = pk;
                dto.provider_host = host;
                dto.provider_owner = owner;
                dto.provider_repo = repo_name;
                dto.remote_connected = true;
            }
        }
    }

    dto
}

fn read_tracked_rows(conn: &rusqlite::Connection) -> Result<Vec<TrackedRepoRow>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, path, canonical_key, name, parent_repo_path, kind, pinned, auto_discovered, added_at_ms
             FROM scm_tracked_repos
             ORDER BY pinned DESC, added_at_ms ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(TrackedRepoRow {
                id: r.get(0)?,
                path: r.get(1)?,
                canonical_key: r.get(2)?,
                name: r.get(3)?,
                parent_repo_path: r.get(4)?,
                kind: parse_repo_kind(&r.get::<_, String>(5)?),
                pinned: r.get::<_, i64>(6)? != 0,
                auto_discovered: r.get::<_, i64>(7)? != 0,
                added_at_ms: r.get(8)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

pub fn list_tracked_repositories() -> Result<Vec<ScmRepository>, String> {
    // Read the registry first and release the pooled DB connection before the
    // git inspection pass. Holding it across dozens of large `git status`
    // calls starved every other command in the app (automations, Vanta, LSP).
    let rows = {
        let conn = db_conn()?;
        read_tracked_rows(&conn)?
    };
    let mut existing = Vec::with_capacity(rows.len());
    for row in rows {
        if Path::new(&row.path).exists() {
            existing.push(inspect_repo(&row));
        }
    }
    Ok(existing)
}

/// Tracked repositories without running a full git status pass per row.
///
/// SCM's inventory view wants branch/ahead/behind/counts and can afford to
/// inspect; the Vanta universe only needs identity (id, path, name, kind) and
/// was blocking its first paint on dozens of large working trees. This is the
/// same registry read with the expensive part left to lazy per-repo refreshes.
pub fn list_tracked_repositories_light() -> Result<Vec<ScmRepository>, String> {
    let conn = db_conn()?;
    let rows = read_tracked_rows(&conn)?;
    let now = chrono::Utc::now().timestamp_millis();
    Ok(rows
        .into_iter()
        .filter(|row| Path::new(&row.path).exists())
        .map(|row| ScmRepository {
            id: row.id,
            path: row.path,
            name: row.name,
            parent_repo_path: row.parent_repo_path,
            kind: row.kind,
            pinned: row.pinned,
            auto_discovered: row.auto_discovered,
            branch: None,
            head_sha: None,
            ahead: 0,
            behind: 0,
            staged_count: 0,
            unstaged_count: 0,
            untracked_count: 0,
            conflicted_count: 0,
            clean: true,
            remote_name: None,
            remote_url: None,
            remote_connected: false,
            provider_kind: None,
            provider_host: None,
            provider_owner: None,
            provider_repo: None,
            last_synced_ms: now,
        })
        .collect())
}

pub fn list_authorized_roots() -> Result<Vec<String>, String> {
    let conn = db_conn()?;
    let mut stmt = conn
        .prepare("SELECT path FROM scm_authorized_roots ORDER BY added_at_ms DESC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

pub fn authorize_directory(dir: &str) -> Result<Vec<String>, String> {
    let path = Path::new(dir);
    if !path.is_dir() {
        return Err(format!("Directory does not exist: {dir}"));
    }
    let (display, key) = normalize_repo_path(path);
    let conn = db_conn()?;
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "INSERT INTO scm_authorized_roots (canonical_key, path, added_at_ms)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(canonical_key) DO NOTHING",
        params![key, display, now],
    )
    .map_err(|e| e.to_string())?;
    list_authorized_roots()
}

pub fn remove_authorized_directory(dir: &str) -> Result<Vec<String>, String> {
    let (_, key) = normalize_repo_path(Path::new(dir));
    let conn = db_conn()?;
    conn.execute(
        "DELETE FROM scm_authorized_roots WHERE canonical_key = ?1",
        params![key],
    )
    .map_err(|e| e.to_string())?;
    list_authorized_roots()
}

fn upsert_repo(
    conn: &rusqlite::Connection,
    repo_root: &Path,
    parent_repo_path: Option<&str>,
    kind: ScmRepoKind,
    auto_discovered: bool,
) -> Result<(TrackedRepoRow, bool), String> {
    let (display, key) = normalize_repo_path(repo_root);
    let name = repo_root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| display.clone());

    let existing_id: Option<String> = conn
        .query_row(
            "SELECT id FROM scm_tracked_repos WHERE canonical_key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let is_new = existing_id.is_none();
    let id = existing_id.unwrap_or_else(|| format!("repo-{}", uuid::Uuid::new_v4()));
    let now = chrono::Utc::now().timestamp_millis();

    conn.execute(
        "INSERT INTO scm_tracked_repos
            (id, path, canonical_key, name, parent_repo_path, kind, pinned, auto_discovered, added_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8)
         ON CONFLICT(canonical_key) DO UPDATE SET
            path = excluded.path,
            parent_repo_path = COALESCE(scm_tracked_repos.parent_repo_path, excluded.parent_repo_path),
            kind = CASE WHEN scm_tracked_repos.auto_discovered = 1 THEN excluded.kind ELSE scm_tracked_repos.kind END",
        params![
            id,
            display,
            key,
            name,
            parent_repo_path,
            kind_as_str(kind),
            if auto_discovered { 1 } else { 0 },
            now
        ],
    )
    .map_err(|e| e.to_string())?;

    let row = conn
        .query_row(
            "SELECT id, path, canonical_key, name, parent_repo_path, kind, pinned, auto_discovered, added_at_ms
             FROM scm_tracked_repos WHERE id = ?1",
            params![id],
            |r| {
                Ok(TrackedRepoRow {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    canonical_key: r.get(2)?,
                    name: r.get(3)?,
                    parent_repo_path: r.get(4)?,
                    kind: parse_repo_kind(&r.get::<_, String>(5)?),
                    pinned: r.get::<_, i64>(6)? != 0,
                    auto_discovered: r.get::<_, i64>(7)? != 0,
                    added_at_ms: r.get(8)?,
                })
            },
        )
        .map_err(|e| e.to_string())?;

    Ok((row, is_new))
}

pub fn add_repository(dir: &str) -> Result<ScmRepository, String> {
    let path = Path::new(dir);
    if !path.is_dir() {
        return Err(format!("Path is not a directory: {dir}"));
    }
    let repo = git2::Repository::discover(path)
        .map_err(|e| format!("Directory is not inside a Git repository: {e}"))?;
    let root = repo.workdir().unwrap_or_else(|| repo.path()).to_path_buf();
    let kind = if repo.is_worktree() {
        ScmRepoKind::Worktree
    } else {
        ScmRepoKind::Root
    };
    let row = {
        let conn = db_conn()?;
        upsert_repo(&conn, &root, None, kind, false)?.0
    };
    Ok(inspect_repo(&row))
}

pub fn remove_repository(id_or_path: &str) -> Result<(), String> {
    let conn = db_conn()?;
    let (_, key) = normalize_repo_path(Path::new(id_or_path));
    conn.execute(
        "DELETE FROM scm_tracked_repos WHERE id = ?1 OR canonical_key = ?2",
        params![id_or_path, key],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn set_repository_pinned(id: &str, pinned: bool) -> Result<ScmRepository, String> {
    let conn = db_conn()?;
    conn.execute(
        "UPDATE scm_tracked_repos SET pinned = ?1 WHERE id = ?2",
        params![if pinned { 1 } else { 0 }, id],
    )
    .map_err(|e| e.to_string())?;
    let rows = read_tracked_rows(&conn)?;
    let row = rows
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| "Tracked repository not found".to_string())?;
    Ok(inspect_repo(&row))
}

struct DiscoveredCandidate {
    path: PathBuf,
    parent_repo: Option<String>,
    kind: ScmRepoKind,
}

fn is_monorepo_root(path: &Path) -> bool {
    path.join("pnpm-workspace.yaml").is_file()
        || path.join("lerna.json").is_file()
        || path.join("nx.json").is_file()
        || path.join("turbo.json").is_file()
        || std::fs::read_to_string(path.join("Cargo.toml"))
            .map(|c| c.contains("[workspace]"))
            .unwrap_or(false)
}

fn discover_in_root(
    root: &Path,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredCandidate>,
) {
    if !root.is_dir() {
        return;
    }

    // 1. Check if `root` itself sits inside a parent Git repo
    let mut root_repo_display: Option<String> = None;
    if let Ok(repo) = git2::Repository::discover(root) {
        if let Some(workdir) = repo.workdir() {
            let (display, key) = normalize_repo_path(workdir);
            let kind = if repo.is_worktree() {
                ScmRepoKind::Worktree
            } else if is_monorepo_root(workdir) {
                ScmRepoKind::Monorepo
            } else {
                ScmRepoKind::Root
            };
            if seen_keys.insert(key) {
                out.push(DiscoveredCandidate {
                    path: PathBuf::from(&display),
                    parent_repo: None,
                    kind,
                });
            }
            root_repo_display = Some(display.clone());

            // Discover linked worktrees of this repo
            discover_worktrees(&display, seen_keys, out);
            // Discover submodules
            if let Ok(subs) = repo.submodules() {
                for sub in subs {
                    let sub_path = workdir.join(sub.path());
                    if sub_path.is_dir() && sub_path.join(".git").exists() {
                        let (s_disp, s_key) = normalize_repo_path(&sub_path);
                        if seen_keys.insert(s_key) {
                            out.push(DiscoveredCandidate {
                                path: PathBuf::from(&s_disp),
                                parent_repo: Some(display.clone()),
                                kind: ScmRepoKind::Submodule,
                            });
                        }
                    }
                }
            }
        }
    }

    // 2. Walk children up to MAX_DISCOVERY_DEPTH to find nested repos & worktrees
    let walker = WalkDir::new(root)
        .min_depth(1)
        .max_depth(MAX_DISCOVERY_DEPTH)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if !entry.file_type().is_dir() {
                return false;
            }
            let name = entry.file_name().to_string_lossy();
            !SKIP_DIR_NAMES
                .iter()
                .any(|skip| name.eq_ignore_ascii_case(skip))
        });

    for entry in walker.flatten() {
        let dir = entry.path();
        let git_marker = dir.join(".git");
        if git_marker.exists() {
            let (disp, key) = normalize_repo_path(dir);
            if !seen_keys.insert(key) {
                continue;
            }
            let kind = if git_marker.is_file() {
                // Submodule or linked worktree
                if let Ok(repo) = git2::Repository::open(dir) {
                    if repo.is_worktree() {
                        ScmRepoKind::Worktree
                    } else {
                        ScmRepoKind::Submodule
                    }
                } else {
                    ScmRepoKind::Nested
                }
            } else if root_repo_display.is_some() {
                ScmRepoKind::Nested
            } else if is_monorepo_root(dir) {
                ScmRepoKind::Monorepo
            } else {
                ScmRepoKind::Root
            };
            out.push(DiscoveredCandidate {
                path: PathBuf::from(&disp),
                parent_repo: root_repo_display.clone(),
                kind,
            });
            discover_worktrees(&disp, seen_keys, out);
        }
    }
}

fn discover_worktrees(
    repo_dir: &str,
    seen_keys: &mut HashSet<String>,
    out: &mut Vec<DiscoveredCandidate>,
) {
    let Ok(output) = crate::git::git_command(repo_dir)
        .args(["worktree", "list", "--porcelain"])
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut is_first = true;
    for line in text.lines() {
        if let Some(raw_path) = line.strip_prefix("worktree ") {
            let wt_path = Path::new(raw_path.trim());
            if !wt_path.is_dir() {
                is_first = false;
                continue;
            }
            let (disp, key) = normalize_repo_path(wt_path);
            if !is_first && seen_keys.insert(key) {
                out.push(DiscoveredCandidate {
                    path: PathBuf::from(&disp),
                    parent_repo: Some(repo_dir.to_string()),
                    kind: ScmRepoKind::Worktree,
                });
            }
            is_first = false;
        }
    }
}

pub fn discover_repositories(extra_roots: &[String]) -> Result<ScmDiscoveryResult, String> {
    let mut search_roots: BTreeMap<String, PathBuf> = BTreeMap::new();

    for project in crate::projects::load_all() {
        let p = PathBuf::from(&project.path);
        if p.is_dir() {
            let (_, k) = normalize_repo_path(&p);
            search_roots.entry(k).or_insert(p);
        }
    }

    let authorized_roots = list_authorized_roots()?;
    for auth_dir in &authorized_roots {
        let p = PathBuf::from(auth_dir);
        if p.is_dir() {
            let (_, k) = normalize_repo_path(&p);
            search_roots.entry(k).or_insert(p);
        }
    }

    for extra in extra_roots {
        let p = PathBuf::from(extra);
        if p.is_dir() {
            let (_, k) = normalize_repo_path(&p);
            search_roots.entry(k).or_insert(p);
        }
    }

    let mut seen_keys = HashSet::new();
    let mut discovered = Vec::new();
    for root in search_roots.values() {
        discover_in_root(root, &mut seen_keys, &mut discovered);
    }

    let conn = db_conn()?;
    let mut newly_discovered = 0usize;
    for cand in discovered {
        if let Ok((_, is_new)) = upsert_repo(
            &conn,
            &cand.path,
            cand.parent_repo.as_deref(),
            cand.kind,
            true,
        ) {
            if is_new {
                newly_discovered += 1;
            }
        }
    }

    let repositories = list_tracked_repositories()?;
    Ok(ScmDiscoveryResult {
        repositories,
        authorized_roots,
        newly_discovered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_provider_extracts_github_and_origin() {
        let (kind, host, owner, repo) =
            detect_provider_from_remote("git@github.com:aethlon/haru.git");
        assert_eq!(kind, Some(ScmProviderKind::Github));
        assert_eq!(host.as_deref(), Some("github.com"));
        assert_eq!(owner.as_deref(), Some("aethlon"));
        assert_eq!(repo.as_deref(), Some("haru"));

        let (okind, ohost, oowner, orepo) =
            detect_provider_from_remote("https://origin.vanta.dev/team/core-engine.git");
        assert_eq!(okind, Some(ScmProviderKind::Origin));
        assert_eq!(ohost.as_deref(), Some("origin.vanta.dev"));
        assert_eq!(oowner.as_deref(), Some("team"));
        assert_eq!(orepo.as_deref(), Some("core-engine"));
    }

    #[test]
    fn normalize_repo_path_is_consistent() {
        let (_, k1) = normalize_repo_path(Path::new("/tmp/foo/bar/"));
        let (_, k2) = normalize_repo_path(Path::new("/tmp/foo/bar"));
        assert_eq!(k1, k2);
    }
}
