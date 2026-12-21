//! Shared DTOs and domain models for HARU's multi-repository Source Control
//! Management (SCM) engine.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScmRepoKind {
    Root,
    Nested,
    Submodule,
    Worktree,
    Monorepo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScmProviderKind {
    Github,
    Origin,
    Gitlab,
    Custom,
}

impl ScmProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Origin => "origin",
            Self::Gitlab => "gitlab",
            Self::Custom => "custom",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "github" => Self::Github,
            "origin" | "vanta-origin" | "vanta_origin" => Self::Origin,
            "gitlab" => Self::Gitlab,
            _ => Self::Custom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScmAuthKind {
    Oauth,
    Pat,
    Ssh,
}

impl ScmAuthKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Oauth => "oauth",
            Self::Pat => "pat",
            Self::Ssh => "ssh",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "oauth" => Self::Oauth,
            "ssh" => Self::Ssh,
            _ => Self::Pat,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmRepository {
    pub id: String,
    pub path: String,
    pub name: String,
    pub parent_repo_path: Option<String>,
    pub kind: ScmRepoKind,
    pub pinned: bool,
    pub auto_discovered: bool,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub staged_count: u32,
    pub unstaged_count: u32,
    pub untracked_count: u32,
    pub conflicted_count: u32,
    pub clean: bool,
    pub remote_name: Option<String>,
    pub remote_url: Option<String>,
    pub remote_connected: bool,
    pub provider_kind: Option<ScmProviderKind>,
    pub provider_host: Option<String>,
    pub provider_owner: Option<String>,
    pub provider_repo: Option<String>,
    pub last_synced_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmDiscoveryResult {
    pub repositories: Vec<ScmRepository>,
    pub authorized_roots: Vec<String>,
    pub newly_discovered: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmFileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub x: char,
    pub y: char,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflicted: bool,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmDiffLine {
    pub origin: String,
    pub old_lineno: Option<u32>,
    pub new_lineno: Option<u32>,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmDiffHunk {
    pub index: usize,
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub raw_patch: String,
    pub lines: Vec<ScmDiffLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmFileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub binary: bool,
    pub is_new: bool,
    pub is_deleted: bool,
    pub staged_hunks: Vec<ScmDiffHunk>,
    pub unstaged_hunks: Vec<ScmDiffHunk>,
    pub raw_unified: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmRefBadge {
    pub name: String,
    pub full_name: String,
    pub kind: String, // "head" | "local" | "remote" | "tag"
    pub lane_color: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmGraphEdge {
    pub from_col: u16,
    pub to_col: u16,
    pub is_merge: bool,
    pub color_index: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmCommitNode {
    pub sha: String,
    pub short_sha: String,
    pub summary: String,
    pub message: String,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub relative_time: String,
    pub parents: Vec<String>,
    pub lane: u16,
    pub color_index: u8,
    pub active_lanes: u16,
    pub edges: Vec<ScmGraphEdge>,
    pub refs: Vec<ScmRefBadge>,
    pub pr_number: Option<u64>,
    pub is_head: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmCommitGraphPage {
    pub commits: Vec<ScmCommitNode>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmCommitFileChange {
    pub path: String,
    pub old_path: Option<String>,
    pub status: String, // "A" | "M" | "D" | "R"
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmCommitDetail {
    pub sha: String,
    pub short_sha: String,
    pub summary: String,
    pub body: String,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub relative_time: String,
    pub parents: Vec<String>,
    pub refs: Vec<ScmRefBadge>,
    pub changed_files: Vec<ScmCommitFileChange>,
    pub pr_number: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmBranchItem {
    pub name: String,
    pub full_name: String,
    pub is_current: bool,
    pub is_remote: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub target_sha: String,
    pub last_commit_summary: String,
    pub last_commit_time: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmStashItem {
    pub index: usize,
    pub message: String,
    pub branch: Option<String>,
    pub timestamp: i64,
    pub relative_time: String,
    pub sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmTagItem {
    pub name: String,
    pub target_sha: String,
    pub message: Option<String>,
    pub tagger: Option<String>,
    pub timestamp: i64,
    pub relative_time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmWorktreeItem {
    pub path: String,
    pub branch: Option<String>,
    pub head_sha: String,
    pub is_main: bool,
    pub locked: bool,
    pub prunable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmRemoteItem {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
    pub provider_kind: Option<ScmProviderKind>,
    pub host: Option<String>,
    pub owner: Option<String>,
    pub repo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmFileHistoryEntry {
    pub sha: String,
    pub short_sha: String,
    pub summary: String,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub relative_time: String,
    pub additions: u32,
    pub deletions: u32,
    pub patch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmBranchComparison {
    pub base_ref: String,
    pub head_ref: String,
    pub ahead: u32,
    pub behind: u32,
    pub commits: Vec<ScmCommitNode>,
    pub files: Vec<ScmCommitFileChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmNavigationCounts {
    pub branches: usize,
    pub stashes: usize,
    pub tags: usize,
    pub worktrees: usize,
    pub remotes: usize,
}

/// Non-secret connection metadata exposed safely to Settings UI / SCM views.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmProviderConnection {
    pub id: String,
    pub provider: ScmProviderKind,
    pub label: String,
    pub host: String,
    pub base_url: String,
    pub auth_kind: ScmAuthKind,
    pub account: Option<String>,
    pub connected: bool,
    pub token_preview: Option<String>,
    pub ssh_key_path: Option<String>,
    pub scopes: Vec<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPrCheck {
    pub name: String,
    pub status: String,     // "queued" | "in_progress" | "completed"
    pub conclusion: String, // "success" | "failure" | "pending" | "neutral" | "cancelled"
    pub details_url: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPrReview {
    pub id: String,
    pub author: String,
    pub state: String, // "approved" | "changes_requested" | "commented" | "pending"
    pub body: String,
    pub submitted_at: String,
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPrComment {
    pub id: String,
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub side: Option<String>,
    pub created_at: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPrChangedFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub patch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPullRequestSummary {
    pub id: String,
    pub repo_id: String,
    pub repo_name: String,
    pub repo_path: String,
    pub provider: ScmProviderKind,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub state: String, // "open" | "closed" | "merged"
    pub draft: bool,
    pub review_requested: bool,
    pub authored_by_me: bool,
    pub review_decision: String, // "approved" | "changes_requested" | "review_required" | "none"
    pub ci_status: String,       // "success" | "failure" | "pending" | "none"
    pub mergeable: Option<bool>,
    pub has_conflicts: bool,
    pub head_branch: String,
    pub base_branch: String,
    pub head_sha: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPrCommit {
    pub sha: String,
    pub short_sha: String,
    pub summary: String,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub relative_time: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPullRequestDetail {
    pub summary: ScmPullRequestSummary,
    pub body: String,
    pub files: Vec<ScmPrChangedFile>,
    pub reviews: Vec<ScmPrReview>,
    pub comments: Vec<ScmPrComment>,
    pub checks: Vec<ScmPrCheck>,
    pub labels: Vec<String>,
    pub requested_reviewers: Vec<String>,
    pub assignees: Vec<String>,
    pub commits: Vec<ScmPrCommit>,
    pub merged_at: Option<String>,
    /// Lowercased login -> avatar URL for everyone referenced by the PR.
    #[serde(default)]
    pub avatar_urls: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmCreatePrInput {
    pub repo_path: String,
    pub title: String,
    pub body: String,
    pub head_branch: String,
    pub base_branch: String,
    #[serde(default)]
    pub draft: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmMergeProofInput {
    pub repo_path: String,
    pub number: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmMergePrInput {
    pub repo_path: String,
    pub number: u64,
    pub strategy: String, // "merge" | "squash" | "rebase"
    pub commit_message: Option<String>,
    /// Set only by a human-confirmed merge action. Agent tool calls leave it
    /// false so merge proof always runs for them.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmReviewInput {
    pub repo_path: String,
    pub number: u64,
    pub state: String, // "approve" | "request_changes" | "comment"
    pub body: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmCommentInput {
    pub repo_path: String,
    pub number: u64,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub side: Option<String>,
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmAuthStatus {
    pub authenticated: bool,
    /// "connection" | "environment" | "git-credential" | "none"
    pub source: String,
    pub account: Option<String>,
    pub host: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmOAuthDeviceStart {
    pub flow_id: String,
    pub verification_url: String,
    pub user_code: String,
    pub interval_secs: u64,
    pub expires_in_secs: u64,
}
