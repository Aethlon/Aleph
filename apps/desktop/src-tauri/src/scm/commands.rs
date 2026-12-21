//! Tauri command surface for HARU's Source Control Management (SCM) engine.

use tauri::{AppHandle, Emitter};

use crate::scm::credentials::{
    default_base_url, delete_connection, detect_local_ssh_keys, list_connections, normalize_host,
    resolve_auth_for_host, save_connection,
};
use crate::scm::ops;
use crate::scm::providers::{
    load_cached_prs, login_origin_credentials, poll_github_device_oauth, provider_impl,
    remote_context_for_path, start_github_device_oauth, sync_pull_requests_across_repos,
};
use crate::scm::registry::{
    add_repository, authorize_directory, discover_repositories, list_authorized_roots,
    list_tracked_repositories, list_tracked_repositories_light, remove_authorized_directory,
    remove_repository, set_repository_pinned,
};
use crate::scm::types::{
    ScmAuthKind, ScmBranchComparison, ScmBranchItem, ScmCommentInput, ScmCommitDetail,
    ScmCommitGraphPage, ScmCreatePrInput, ScmDiscoveryResult, ScmFileChange, ScmFileDiff,
    ScmFileHistoryEntry, ScmMergePrInput, ScmNavigationCounts, ScmOAuthDeviceStart,
    ScmProviderConnection, ScmProviderKind, ScmPullRequestDetail, ScmPullRequestSummary,
    ScmRemoteItem, ScmRepository, ScmReviewInput, ScmStashItem, ScmTagItem, ScmWorktreeItem,
};
use crate::scm::watcher::sync_watched_repositories;

fn refresh_watcher(app: &AppHandle) {
    if let Ok(repos) = list_tracked_repositories_light() {
        let paths: Vec<String> = repos.into_iter().map(|r| r.path).collect();
        sync_watched_repositories(app, &paths);
    }
}

// ── Repository Discovery & Registry ───────────────────────────────────────────

#[tauri::command]
pub async fn scm_list_repositories(app_handle: AppHandle) -> Result<Vec<ScmRepository>, String> {
    let app = app_handle.clone();
    let repos = tauri::async_runtime::spawn_blocking(list_tracked_repositories_light)
        .await
        .map_err(|e| format!("scm_list_repositories join failed: {e}"))??;
    let paths: Vec<String> = repos.iter().map(|r| r.path.clone()).collect();
    sync_watched_repositories(&app, &paths);
    Ok(repos)
}

#[tauri::command]
pub async fn scm_discover_repositories(
    app_handle: AppHandle,
    extra_roots: Option<Vec<String>>,
) -> Result<ScmDiscoveryResult, String> {
    let roots = extra_roots.unwrap_or_default();
    let res = tauri::async_runtime::spawn_blocking(move || discover_repositories(&roots))
        .await
        .map_err(|e| format!("scm_discover_repositories join failed: {e}"))??;
    let paths: Vec<String> = res.repositories.iter().map(|r| r.path.clone()).collect();
    sync_watched_repositories(&app_handle, &paths);
    let _ = app_handle.emit("scm:registry-changed", ());
    Ok(res)
}

#[tauri::command]
pub async fn scm_add_repository(
    app_handle: AppHandle,
    path: String,
) -> Result<ScmRepository, String> {
    let repo = tauri::async_runtime::spawn_blocking(move || add_repository(&path))
        .await
        .map_err(|e| format!("scm_add_repository join failed: {e}"))??;
    refresh_watcher(&app_handle);
    let _ = app_handle.emit("scm:registry-changed", ());
    Ok(repo)
}

#[tauri::command]
pub async fn scm_remove_repository(
    app_handle: AppHandle,
    id_or_path: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || remove_repository(&id_or_path))
        .await
        .map_err(|e| format!("scm_remove_repository join failed: {e}"))??;
    refresh_watcher(&app_handle);
    let _ = app_handle.emit("scm:registry-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn scm_pin_repository(
    app_handle: AppHandle,
    id: String,
    pinned: bool,
) -> Result<ScmRepository, String> {
    let repo = tauri::async_runtime::spawn_blocking(move || set_repository_pinned(&id, pinned))
        .await
        .map_err(|e| format!("scm_pin_repository join failed: {e}"))??;
    let _ = app_handle.emit("scm:registry-changed", ());
    Ok(repo)
}

#[tauri::command]
pub async fn scm_list_authorized_roots() -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(list_authorized_roots)
        .await
        .map_err(|e| format!("scm_list_authorized_roots join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_authorize_directory(
    app_handle: AppHandle,
    dir: String,
) -> Result<ScmDiscoveryResult, String> {
    let res = tauri::async_runtime::spawn_blocking(move || {
        authorize_directory(&dir)?;
        discover_repositories(&[])
    })
    .await
    .map_err(|e| format!("scm_authorize_directory join failed: {e}"))??;
    refresh_watcher(&app_handle);
    let _ = app_handle.emit("scm:registry-changed", ());
    Ok(res)
}

#[tauri::command]
pub async fn scm_remove_authorized_directory(dir: String) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || remove_authorized_directory(&dir))
        .await
        .map_err(|e| format!("scm_remove_authorized_directory join failed: {e}"))?
}

// ── Commit Graph, Details, Diffs, Hunk Staging ────────────────────────────────

#[tauri::command]
pub async fn scm_commit_graph(
    dir: String,
    branch_filter: Option<String>,
    search: Option<String>,
    include_merges: Option<bool>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<ScmCommitGraphPage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        ops::commit_graph(
            &dir,
            branch_filter.as_deref(),
            search.as_deref(),
            include_merges.unwrap_or(true),
            offset.unwrap_or(0),
            limit.unwrap_or(80).clamp(10, 500),
        )
    })
    .await
    .map_err(|e| format!("scm_commit_graph join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_commit_detail(dir: String, sha: String) -> Result<ScmCommitDetail, String> {
    tauri::async_runtime::spawn_blocking(move || ops::commit_detail(&dir, &sha))
        .await
        .map_err(|e| format!("scm_commit_detail join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_commit_file_diff(
    dir: String,
    sha: String,
    file_path: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || ops::commit_file_diff(&dir, &sha, &file_path))
        .await
        .map_err(|e| format!("scm_commit_file_diff join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_changed_files(dir: String) -> Result<Vec<ScmFileChange>, String> {
    tauri::async_runtime::spawn_blocking(move || ops::list_changed_files(&dir))
        .await
        .map_err(|e| format!("scm_changed_files join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_file_diff(dir: String, path: String) -> Result<ScmFileDiff, String> {
    tauri::async_runtime::spawn_blocking(move || ops::file_diff_structured(&dir, &path))
        .await
        .map_err(|e| format!("scm_file_diff join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_apply_hunk(
    app_handle: AppHandle,
    dir: String,
    raw_patch: String,
    mode: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::apply_hunk_patch(&dir_c, &raw_patch, &mode))
        .await
        .map_err(|e| format!("scm_apply_hunk join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_stage_file(
    app_handle: AppHandle,
    dir: String,
    path: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::stage_file(&dir_c, &path))
        .await
        .map_err(|e| format!("scm_stage_file join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_unstage_file(
    app_handle: AppHandle,
    dir: String,
    path: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::unstage_file(&dir_c, &path))
        .await
        .map_err(|e| format!("scm_unstage_file join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_stage_all(app_handle: AppHandle, dir: String) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::stage_all(&dir_c))
        .await
        .map_err(|e| format!("scm_stage_all join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_unstage_all(app_handle: AppHandle, dir: String) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::unstage_all(&dir_c))
        .await
        .map_err(|e| format!("scm_unstage_all join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_discard_file(
    app_handle: AppHandle,
    dir: String,
    path: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::discard_file(&dir_c, &path))
        .await
        .map_err(|e| format!("scm_discard_file join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_commit(
    app_handle: AppHandle,
    dir: String,
    message: String,
    amend: Option<bool>,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        ops::commit(&dir_c, &message, amend.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("scm_commit join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_fetch(
    app_handle: AppHandle,
    dir: String,
    remote: Option<String>,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res =
        tauri::async_runtime::spawn_blocking(move || ops::fetch_remote(&dir_c, remote.as_deref()))
            .await
            .map_err(|e| format!("scm_fetch join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_pull(
    app_handle: AppHandle,
    dir: String,
    remote: Option<String>,
    branch: Option<String>,
    rebase: Option<bool>,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        ops::pull_remote(
            &dir_c,
            remote.as_deref(),
            branch.as_deref(),
            rebase.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("scm_pull join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_push(
    app_handle: AppHandle,
    dir: String,
    remote: Option<String>,
    branch: Option<String>,
    force_with_lease: Option<bool>,
    set_upstream: Option<bool>,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        ops::push_remote(
            &dir_c,
            remote.as_deref(),
            branch.as_deref(),
            force_with_lease.unwrap_or(false),
            set_upstream.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("scm_push join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

// ── Branches, Stashes, Tags, Worktrees, Remotes, Revert, Cherry-Pick ──────────

#[tauri::command]
pub async fn scm_navigation_counts(dir: String) -> Result<ScmNavigationCounts, String> {
    tauri::async_runtime::spawn_blocking(move || ops::navigation_counts(&dir))
        .await
        .map_err(|e| format!("scm_navigation_counts join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_branches(dir: String) -> Result<Vec<ScmBranchItem>, String> {
    tauri::async_runtime::spawn_blocking(move || ops::list_branches(&dir))
        .await
        .map_err(|e| format!("scm_branches join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_create_branch(
    app_handle: AppHandle,
    dir: String,
    name: String,
    from_ref: Option<String>,
    checkout: Option<bool>,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ops::create_branch(&dir_c, &name, from_ref.as_deref(), checkout.unwrap_or(true))
    })
    .await
    .map_err(|e| format!("scm_create_branch join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_checkout(
    app_handle: AppHandle,
    dir: String,
    target: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::checkout_ref(&dir_c, &target))
        .await
        .map_err(|e| format!("scm_checkout join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_checkout_remote(
    app_handle: AppHandle,
    dir: String,
    remote_branch: String,
    local_name: Option<String>,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ops::checkout_remote_branch(&dir_c, &remote_branch, local_name.as_deref())
    })
    .await
    .map_err(|e| format!("scm_checkout_remote join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_delete_branch(
    app_handle: AppHandle,
    dir: String,
    name: String,
    force: Option<bool>,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ops::delete_branch(&dir_c, &name, force.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("scm_delete_branch join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_rename_branch(
    app_handle: AppHandle,
    dir: String,
    old_name: String,
    new_name: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::rename_branch(&dir_c, &old_name, &new_name))
        .await
        .map_err(|e| format!("scm_rename_branch join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_merge_branch(
    app_handle: AppHandle,
    dir: String,
    branch: String,
    no_ff: Option<bool>,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        ops::merge_branch(&dir_c, &branch, no_ff.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("scm_merge_branch join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_rebase_branch(
    app_handle: AppHandle,
    dir: String,
    onto_branch: String,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res =
        tauri::async_runtime::spawn_blocking(move || ops::rebase_branch(&dir_c, &onto_branch))
            .await
            .map_err(|e| format!("scm_rebase_branch join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_cherry_pick(
    app_handle: AppHandle,
    dir: String,
    sha: String,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || ops::cherry_pick(&dir_c, &sha))
        .await
        .map_err(|e| format!("scm_cherry_pick join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_revert_commit(
    app_handle: AppHandle,
    dir: String,
    sha: String,
) -> Result<String, String> {
    let dir_c = dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || ops::revert_commit(&dir_c, &sha))
        .await
        .map_err(|e| format!("scm_revert_commit join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_abort_operation(app_handle: AppHandle, dir: String) -> Result<String, String> {
    let dir_c = dir.clone();
    let res = tauri::async_runtime::spawn_blocking(move || ops::abort_merge_or_rebase(&dir_c))
        .await
        .map_err(|e| format!("scm_abort_operation join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(res)
}

#[tauri::command]
pub async fn scm_stashes(dir: String) -> Result<Vec<ScmStashItem>, String> {
    tauri::async_runtime::spawn_blocking(move || ops::list_stashes(&dir))
        .await
        .map_err(|e| format!("scm_stashes join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_stash_save(
    app_handle: AppHandle,
    dir: String,
    message: String,
    include_untracked: Option<bool>,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ops::stash_save(&dir_c, &message, include_untracked.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("scm_stash_save join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_stash_apply(
    app_handle: AppHandle,
    dir: String,
    index: usize,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::stash_apply(&dir_c, index))
        .await
        .map_err(|e| format!("scm_stash_apply join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_stash_pop(app_handle: AppHandle, dir: String, index: usize) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::stash_pop(&dir_c, index))
        .await
        .map_err(|e| format!("scm_stash_pop join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_stash_drop(
    app_handle: AppHandle,
    dir: String,
    index: usize,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::stash_drop(&dir_c, index))
        .await
        .map_err(|e| format!("scm_stash_drop join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_tags(dir: String) -> Result<Vec<ScmTagItem>, String> {
    tauri::async_runtime::spawn_blocking(move || ops::list_tags(&dir))
        .await
        .map_err(|e| format!("scm_tags join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_create_tag(
    app_handle: AppHandle,
    dir: String,
    name: String,
    target: Option<String>,
    message: Option<String>,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ops::create_tag(&dir_c, &name, target.as_deref(), message.as_deref())
    })
    .await
    .map_err(|e| format!("scm_create_tag join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_delete_tag(
    app_handle: AppHandle,
    dir: String,
    name: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::delete_tag(&dir_c, &name))
        .await
        .map_err(|e| format!("scm_delete_tag join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_push_tag(
    dir: String,
    remote: Option<String>,
    name: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || ops::push_tag(&dir, remote.as_deref(), &name))
        .await
        .map_err(|e| format!("scm_push_tag join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_worktrees(dir: String) -> Result<Vec<ScmWorktreeItem>, String> {
    tauri::async_runtime::spawn_blocking(move || ops::list_worktrees(&dir))
        .await
        .map_err(|e| format!("scm_worktrees join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_add_worktree(
    app_handle: AppHandle,
    dir: String,
    path: String,
    branch: Option<String>,
    create_branch: Option<bool>,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ops::add_worktree(
            &dir_c,
            &path,
            branch.as_deref(),
            create_branch.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("scm_add_worktree join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_remove_worktree(
    app_handle: AppHandle,
    dir: String,
    worktree_path: String,
    force: Option<bool>,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        ops::remove_worktree(&dir_c, &worktree_path, force.unwrap_or(false))
    })
    .await
    .map_err(|e| format!("scm_remove_worktree join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_prune_worktrees(app_handle: AppHandle, dir: String) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::prune_worktrees(&dir_c))
        .await
        .map_err(|e| format!("scm_prune_worktrees join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_remotes(dir: String) -> Result<Vec<ScmRemoteItem>, String> {
    tauri::async_runtime::spawn_blocking(move || ops::list_remotes(&dir))
        .await
        .map_err(|e| format!("scm_remotes join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_add_remote(
    app_handle: AppHandle,
    dir: String,
    name: String,
    url: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::add_remote(&dir_c, &name, &url))
        .await
        .map_err(|e| format!("scm_add_remote join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_remove_remote(
    app_handle: AppHandle,
    dir: String,
    name: String,
) -> Result<(), String> {
    let dir_c = dir.clone();
    tauri::async_runtime::spawn_blocking(move || ops::remove_remote(&dir_c, &name))
        .await
        .map_err(|e| format!("scm_remove_remote join failed: {e}"))??;
    let _ = app_handle.emit("scm:repo-updated", serde_json::json!({ "repoPath": dir }));
    Ok(())
}

#[tauri::command]
pub async fn scm_file_history(
    dir: String,
    file_path: String,
    limit: Option<usize>,
) -> Result<Vec<ScmFileHistoryEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        ops::file_history(&dir, &file_path, limit.unwrap_or(50))
    })
    .await
    .map_err(|e| format!("scm_file_history join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_line_history(
    dir: String,
    file_path: String,
    start_line: u32,
    end_line: u32,
    limit: Option<usize>,
) -> Result<Vec<ScmFileHistoryEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        ops::line_history(&dir, &file_path, start_line, end_line, limit.unwrap_or(40))
    })
    .await
    .map_err(|e| format!("scm_line_history join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_previous_revision(
    dir: String,
    file_path: String,
    target_rev: Option<String>,
) -> Result<(String, String), String> {
    tauri::async_runtime::spawn_blocking(move || {
        ops::previous_revision_content(&dir, &file_path, target_rev.as_deref())
    })
    .await
    .map_err(|e| format!("scm_previous_revision join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_compare_branches(
    dir: String,
    base_ref: String,
    head_ref: String,
) -> Result<ScmBranchComparison, String> {
    tauri::async_runtime::spawn_blocking(move || ops::compare_branches(&dir, &base_ref, &head_ref))
        .await
        .map_err(|e| format!("scm_compare_branches join failed: {e}"))?
}

// ── Secure Credentials & Provider Connections (Settings) ──────────────────────

#[tauri::command]
pub async fn scm_list_provider_connections() -> Result<Vec<ScmProviderConnection>, String> {
    tauri::async_runtime::spawn_blocking(list_connections)
        .await
        .map_err(|e| format!("scm_list_provider_connections join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_detect_ssh_keys() -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(|| Ok(detect_local_ssh_keys()))
        .await
        .map_err(|e| format!("scm_detect_ssh_keys join failed: {e}"))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn scm_save_provider_connection(
    provider: String,
    label: String,
    host: String,
    base_url: Option<String>,
    auth_kind: String,
    account: Option<String>,
    secret: Option<String>,
    ssh_key_path: Option<String>,
    verify: Option<bool>,
) -> Result<ScmProviderConnection, String> {
    let prov = ScmProviderKind::parse(&provider);
    let kind = ScmAuthKind::parse(&auth_kind);
    let clean_host = normalize_host(&host);
    let resolved_base = base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| default_base_url(prov, &clean_host));

    let mut verified_account = account;
    if verify.unwrap_or(true) && !matches!(kind, ScmAuthKind::Ssh) {
        if let Some(ref raw_token) = secret.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(impl_ref) = provider_impl(prov) {
                verified_account = Some(
                    impl_ref
                        .verify_token(&resolved_base, raw_token.trim())
                        .await?,
                );
            }
        }
    }

    tauri::async_runtime::spawn_blocking(move || {
        save_connection(
            prov,
            &label,
            &clean_host,
            Some(&resolved_base),
            kind,
            verified_account.as_deref(),
            secret.as_deref(),
            ssh_key_path.as_deref(),
            &[],
        )
    })
    .await
    .map_err(|e| format!("scm_save_provider_connection join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_auth_status(
    provider: String,
    host: String,
) -> Result<crate::scm::types::ScmAuthStatus, String> {
    let prov = ScmProviderKind::parse(&provider);
    tauri::async_runtime::spawn_blocking(move || {
        Ok(crate::scm::credentials::auth_status_for_host(prov, &host))
    })
    .await
    .map_err(|e| format!("scm_auth_status join failed: {e}"))?
}

#[tauri::command]
pub async fn scm_delete_provider_connection(id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || delete_connection(&id))
        .await
        .map_err(|e| format!("scm_delete_provider_connection join failed: {e}"))?
}

#[tauri::command]
pub fn scm_github_oauth_config(
    app_handle: AppHandle,
) -> Result<crate::scm::oauth_config::GitHubOAuthConfig, String> {
    crate::scm::oauth_config::get_config(&app_handle)
}

#[tauri::command]
pub fn scm_github_oauth_set_config(
    app_handle: AppHandle,
    client_id: String,
    client_secret: Option<String>,
) -> Result<crate::scm::oauth_config::GitHubOAuthConfig, String> {
    crate::scm::oauth_config::set_config(&app_handle, &client_id, client_secret.as_deref())
}

#[tauri::command]
pub fn scm_github_oauth_clear_config(
    app_handle: AppHandle,
) -> Result<crate::scm::oauth_config::GitHubOAuthConfig, String> {
    crate::scm::oauth_config::clear_config(&app_handle)
}

#[tauri::command]
pub async fn scm_github_device_start(
    app_handle: AppHandle,
    host: Option<String>,
    client_id: String,
) -> Result<ScmOAuthDeviceStart, String> {
    let broker_enabled = std::env::var("HARU_GITHUB_OAUTH_BROKER")
        .map(|value| {
            !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off"
            )
        })
        .unwrap_or(true);
    if broker_enabled {
        match crate::scm::github_broker::start_brokered_device_flow(&app_handle, host.clone()).await
        {
            Ok(flow) => return Ok(flow),
            Err(broker_error) => {
                // Fall back to a locally configured OAuth app only when one is
                // available; otherwise surface the broker's clear setup error.
                let local_id = if !client_id.trim().is_empty() {
                    Some(client_id.trim().to_string())
                } else {
                    crate::scm::oauth_config::resolve_client_id(None).ok()
                };
                if let Some(resolved) = local_id {
                    if let Ok(flow) = start_github_device_oauth(host, resolved).await {
                        return Ok(flow);
                    }
                }
                return Err(broker_error);
            }
        }
    }
    let resolved = crate::scm::oauth_config::resolve_client_id(Some(&client_id))?;
    start_github_device_oauth(host, resolved).await
}

#[tauri::command]
pub async fn scm_github_device_poll(
    app_handle: AppHandle,
    flow_id: String,
) -> Result<Option<ScmProviderConnection>, String> {
    if let Some(broker_flow) = flow_id.strip_prefix("broker:") {
        return crate::scm::github_broker::poll_brokered_device_flow(&app_handle, broker_flow)
            .await;
    }
    poll_github_device_oauth(&flow_id).await
}

#[tauri::command]
pub async fn scm_origin_login(
    base_url: String,
    login: String,
    password: String,
) -> Result<ScmProviderConnection, String> {
    login_origin_credentials(&base_url, &login, &password).await
}

// ── Pull Requests (Unified Across Providers) ──────────────────────────────────

#[tauri::command]
pub async fn scm_list_pull_requests(
    state: Option<String>,
    use_cache_only: Option<bool>,
) -> Result<Vec<ScmPullRequestSummary>, String> {
    let repos = tauri::async_runtime::spawn_blocking(list_tracked_repositories)
        .await
        .map_err(|e| format!("scm_list_pull_requests join failed: {e}"))??;
    if use_cache_only.unwrap_or(false) {
        let ids: Vec<String> = repos.iter().map(|r| r.id.clone()).collect();
        return Ok(load_cached_prs(&ids));
    }
    let st = state.unwrap_or_else(|| "open".to_string());
    Ok(sync_pull_requests_across_repos(&repos, &st).await)
}

#[tauri::command]
pub async fn scm_get_pull_request(
    repo_path: String,
    number: u64,
) -> Result<ScmPullRequestDetail, String> {
    let ctx = tauri::async_runtime::spawn_blocking(move || remote_context_for_path(&repo_path))
        .await
        .map_err(|e| e.to_string())??;
    let provider = provider_impl(ctx.provider)
        .ok_or_else(|| "Hosting provider does not support PR details.".to_string())?;
    let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
    provider.get_pr_detail(&ctx, &auth, number).await
}

#[tauri::command]
pub async fn scm_create_pull_request(
    input: ScmCreatePrInput,
) -> Result<ScmPullRequestSummary, String> {
    let repo_path = input.repo_path.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || remote_context_for_path(&repo_path))
        .await
        .map_err(|e| e.to_string())??;
    let provider = provider_impl(ctx.provider)
        .ok_or_else(|| "Hosting provider does not support PR creation.".to_string())?;
    let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
    provider.create_pr(&ctx, &auth, &input).await
}

#[tauri::command]
pub async fn scm_review_pull_request(input: ScmReviewInput) -> Result<(), String> {
    let repo_path = input.repo_path.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || remote_context_for_path(&repo_path))
        .await
        .map_err(|e| e.to_string())??;
    let provider = provider_impl(ctx.provider)
        .ok_or_else(|| "Hosting provider does not support PR reviews.".to_string())?;
    let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
    provider.submit_review(&ctx, &auth, &input).await
}

#[tauri::command]
pub async fn scm_comment_pull_request(input: ScmCommentInput) -> Result<(), String> {
    let repo_path = input.repo_path.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || remote_context_for_path(&repo_path))
        .await
        .map_err(|e| e.to_string())??;
    let provider = provider_impl(ctx.provider)
        .ok_or_else(|| "Hosting provider does not support PR comments.".to_string())?;
    let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
    provider.post_comment(&ctx, &auth, &input).await
}

/// Independent proof for one pull request: green checks, mergeable state and
/// a diff with no red flags.
async fn merge_proof_for(
    ctx: &crate::scm::providers::RepoRemoteContext,
    auth: &crate::scm::credentials::ResolvedProviderAuth,
    provider: &dyn crate::scm::providers::ScmHostingProvider,
    number: u64,
) -> Result<crate::agent::merge_proof::MergeProof, String> {
    let detail = provider.get_pr_detail(ctx, auth, number).await?;
    Ok(crate::agent::merge_proof::evaluate(
        detail.summary.mergeable,
        detail.summary.has_conflicts,
        &detail.checks,
        &detail.files,
        None,
        matches!(ctx.provider, crate::scm::types::ScmProviderKind::Github),
    ))
}

#[tauri::command]
pub async fn scm_merge_proof(
    input: crate::scm::types::ScmMergeProofInput,
) -> Result<crate::agent::merge_proof::MergeProof, String> {
    let repo_path = input.repo_path.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || remote_context_for_path(&repo_path))
        .await
        .map_err(|e| e.to_string())??;
    let provider = provider_impl(ctx.provider)
        .ok_or_else(|| "Hosting provider does not support PR merges.".to_string())?;
    let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
    merge_proof_for(&ctx, &auth, provider.as_ref(), input.number).await
}

#[tauri::command]
pub async fn scm_merge_pull_request(input: ScmMergePrInput) -> Result<(), String> {
    let repo_path = input.repo_path.clone();
    let ctx = tauri::async_runtime::spawn_blocking(move || remote_context_for_path(&repo_path))
        .await
        .map_err(|e| e.to_string())??;
    let provider = provider_impl(ctx.provider)
        .ok_or_else(|| "Hosting provider does not support PR merges.".to_string())?;
    let auth = resolve_auth_for_host(ctx.provider, &ctx.host);
    // An agent merge has no force flag: proof must pass. A human-confirmed
    // merge action sets it after seeing the proof.
    if !input.force {
        let proof = merge_proof_for(&ctx, &auth, provider.as_ref(), input.number).await?;
        if !proof.ready {
            return Err(proof.summary());
        }
    }
    provider.merge_pr(&ctx, &auth, &input).await
}
