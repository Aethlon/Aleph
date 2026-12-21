use crate::zed_git::types::{BlameEntry, GitRemote, PullRequest, StashEntry};

#[tauri::command]
pub async fn git_blame(file_path: String) -> Result<Vec<BlameEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || crate::zed_git::blame::run_blame(&file_path))
        .await
        .map_err(|e| format!("git_blame join failed: {}", e))?
}

#[tauri::command]
pub async fn git_stash_list(dir: String) -> Result<Vec<StashEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || crate::zed_git::stash::stash_list(&dir))
        .await
        .map_err(|e| format!("git_stash_list join failed: {}", e))?
}

#[tauri::command]
pub async fn git_stash_save(dir: String, message: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::zed_git::stash::stash_save(&dir, &message))
        .await
        .map_err(|e| format!("git_stash_save join failed: {}", e))?
}

#[tauri::command]
pub async fn git_stash_apply(dir: String, index: usize) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::zed_git::stash::stash_apply(&dir, index))
        .await
        .map_err(|e| format!("git_stash_apply join failed: {}", e))?
}

#[tauri::command]
pub async fn git_stash_drop(dir: String, index: usize) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::zed_git::stash::stash_drop(&dir, index))
        .await
        .map_err(|e| format!("git_stash_drop join failed: {}", e))?
}

#[tauri::command]
pub async fn git_fetch_remotes(dir: String) -> Result<Vec<GitRemote>, String> {
    tauri::async_runtime::spawn_blocking(move || crate::zed_git::remote::fetch_remotes(&dir))
        .await
        .map_err(|e| format!("git_fetch_remotes join failed: {}", e))?
}

#[tauri::command]
pub async fn git_list_prs(dir: String) -> Result<Vec<PullRequest>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::zed_git::hosting_provider::list_open_prs(&dir)
    })
    .await
    .map_err(|e| format!("git_list_prs join failed: {}", e))?
}

#[tauri::command]
pub async fn git_create_pr(
    dir: String,
    title: String,
    body: String,
    head: String,
    base: String,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::zed_git::hosting_provider::create_pr(&dir, &title, &body, &head, &base)
    })
    .await
    .map_err(|e| format!("git_create_pr join failed: {}", e))?
}

#[tauri::command]
pub async fn git_post_pr_review_comments(
    dir: String,
    head_branch: String,
    comments: Vec<crate::zed_git::hosting_provider::HostedReviewComment>,
) -> Result<crate::zed_git::hosting_provider::HostedReviewResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::zed_git::hosting_provider::post_review_comments(&dir, &head_branch, comments)
    })
    .await
    .map_err(|e| format!("git_post_pr_review_comments join failed: {}", e))?
}
