import { invoke } from '../transport';

export type ScmRepoKind = 'root' | 'nested' | 'submodule' | 'worktree' | 'monorepo';
export type ScmProviderKind = 'github' | 'origin' | 'gitlab' | 'custom';
export type ScmAuthKind = 'oauth' | 'pat' | 'ssh';

export interface ScmRepository {
  id: string;
  path: string;
  name: string;
  parentRepoPath: string | null;
  kind: ScmRepoKind;
  pinned: boolean;
  autoDiscovered: boolean;
  branch: string | null;
  headSha: string | null;
  ahead: number;
  behind: number;
  stagedCount: number;
  unstagedCount: number;
  untrackedCount: number;
  conflictedCount: number;
  clean: boolean;
  remoteName: string | null;
  remoteUrl: string | null;
  remoteConnected: boolean;
  providerKind: ScmProviderKind | null;
  providerHost: string | null;
  providerOwner: string | null;
  providerRepo: string | null;
  lastSyncedMs: number;
}

export interface ScmDiscoveryResult {
  repositories: ScmRepository[];
  authorizedRoots: string[];
  newlyDiscovered: number;
}

export interface ScmFileChange {
  path: string;
  oldPath: string | null;
  x: string;
  y: string;
  staged: boolean;
  unstaged: boolean;
  untracked: boolean;
  conflicted: boolean;
  additions: number;
  deletions: number;
}

export interface ScmDiffLine {
  origin: string;
  oldLineno: number | null;
  newLineno: number | null;
  content: string;
}

export interface ScmDiffHunk {
  index: number;
  header: string;
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  rawPatch: string;
  lines: ScmDiffLine[];
}

export interface ScmFileDiff {
  path: string;
  oldPath: string | null;
  binary: boolean;
  isNew: boolean;
  isDeleted: boolean;
  stagedHunks: ScmDiffHunk[];
  unstagedHunks: ScmDiffHunk[];
  rawUnified: string;
}

export interface ScmRefBadge {
  name: string;
  fullName: string;
  kind: 'head' | 'local' | 'remote' | 'tag';
  laneColor: number;
}

export interface ScmGraphEdge {
  fromCol: number;
  toCol: number;
  isMerge: boolean;
  colorIndex: number;
}

export interface ScmCommitNode {
  sha: string;
  shortSha: string;
  summary: string;
  message: string;
  author: string;
  authorEmail: string;
  timestamp: number;
  relativeTime: string;
  parents: string[];
  lane: number;
  colorIndex: number;
  activeLanes: number;
  edges: ScmGraphEdge[];
  refs: ScmRefBadge[];
  prNumber: number | null;
  isHead: boolean;
}

export interface ScmCommitGraphPage {
  commits: ScmCommitNode[];
  nextCursor: string | null;
  hasMore: boolean;
}

export interface ScmCommitFileChange {
  path: string;
  oldPath: string | null;
  status: string;
  additions: number;
  deletions: number;
}

export interface ScmCommitDetail {
  sha: string;
  shortSha: string;
  summary: string;
  body: string;
  author: string;
  authorEmail: string;
  timestamp: number;
  relativeTime: string;
  parents: string[];
  refs: ScmRefBadge[];
  changedFiles: ScmCommitFileChange[];
  prNumber: number | null;
}

export interface ScmBranchItem {
  name: string;
  fullName: string;
  isCurrent: boolean;
  isRemote: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  targetSha: string;
  lastCommitSummary: string;
  lastCommitTime: number;
}

export interface ScmStashItem {
  index: number;
  message: string;
  branch: string | null;
  timestamp: number;
  relativeTime: string;
  sha: string | null;
}

export interface ScmTagItem {
  name: string;
  targetSha: string;
  message: string | null;
  tagger: string | null;
  timestamp: number;
  relativeTime: string;
}

export interface ScmWorktreeItem {
  path: string;
  branch: string | null;
  headSha: string;
  isMain: boolean;
  locked: boolean;
  prunable: boolean;
}

export interface ScmRemoteItem {
  name: string;
  fetchUrl: string;
  pushUrl: string;
  providerKind: ScmProviderKind | null;
  host: string | null;
  owner: string | null;
  repo: string | null;
}

export interface ScmFileHistoryEntry {
  sha: string;
  shortSha: string;
  summary: string;
  author: string;
  authorEmail: string;
  timestamp: number;
  relativeTime: string;
  additions: number;
  deletions: number;
  patch: string;
}

export interface ScmBranchComparison {
  baseRef: string;
  headRef: string;
  ahead: number;
  behind: number;
  commits: ScmCommitNode[];
  files: ScmCommitFileChange[];
}

export interface ScmNavigationCounts {
  branches: number;
  stashes: number;
  tags: number;
  worktrees: number;
  remotes: number;
}

export interface ScmProviderConnection {
  id: string;
  provider: ScmProviderKind;
  label: string;
  host: string;
  baseUrl: string;
  authKind: ScmAuthKind;
  account: string | null;
  connected: boolean;
  tokenPreview: string | null;
  sshKeyPath: string | null;
  scopes: string[];
  updatedAtMs: number;
}

export interface ScmPrCheck {
  name: string;
  status: string;
  conclusion: string;
  detailsUrl: string | null;
  description: string | null;
}

export interface ScmPrReview {
  id: string;
  author: string;
  state: string;
  body: string;
  submittedAt: string;
  commitSha: string | null;
}

export interface ScmPrComment {
  id: string;
  author: string;
  body: string;
  path: string | null;
  line: number | null;
  side: string | null;
  createdAt: string;
  resolved: boolean;
}

export interface ScmPrChangedFile {
  path: string;
  previousPath: string | null;
  status: string;
  additions: number;
  deletions: number;
  patch: string;
}

export interface ScmPullRequestSummary {
  id: string;
  repoId: string;
  repoName: string;
  repoPath: string;
  provider: ScmProviderKind;
  number: number;
  title: string;
  url: string;
  author: string;
  state: string;
  draft: boolean;
  reviewRequested: boolean;
  authoredByMe: boolean;
  reviewDecision: string;
  ciStatus: string;
  mergeable: boolean | null;
  hasConflicts: boolean;
  headBranch: string;
  baseBranch: string;
  headSha: string | null;
  createdAt: string;
  updatedAt: string;
  additions: number;
  deletions: number;
  changedFilesCount: number;
}

export interface ScmPrCommit {
  sha: string;
  shortSha: string;
  summary: string;
  author: string;
  authorEmail: string;
  timestamp: number;
  relativeTime: string;
}

export interface ScmPullRequestDetail {
  avatarUrls?: Record<string, string>;
  summary: ScmPullRequestSummary;
  body: string;
  files: ScmPrChangedFile[];
  reviews: ScmPrReview[];
  comments: ScmPrComment[];
  checks: ScmPrCheck[];
  labels: string[];
  requestedReviewers: string[];
  assignees: string[];
  commits: ScmPrCommit[];
  mergedAt: string | null;
}

export interface ScmOAuthDeviceStart {
  flowId: string;
  verificationUrl: string;
  userCode: string;
  intervalSecs: number;
  expiresInSecs: number;
}

export interface ScmAuthStatus {
  authenticated: boolean;
  source: 'connection' | 'environment' | 'git-credential' | 'none' | string;
  account: string | null;
  host: string;
}

export interface GitHubOAuthConfig {
  configured: boolean;
  clientId: string | null;
  clientSecretSet: boolean;
  callbackUrl: string;
  source: string | null;
  authorizeUrl: string;
  deviceCodeUrl: string;
  tokenUrl: string;
}

// ── API calls ─────────────────────────────────────────────────────────────────

export const scmListRepositories = (): Promise<ScmRepository[]> =>
  invoke<ScmRepository[]>('scm_list_repositories');

export const scmDiscoverRepositories = (extraRoots?: string[]): Promise<ScmDiscoveryResult> =>
  invoke<ScmDiscoveryResult>('scm_discover_repositories', { extraRoots });

export const scmAddRepository = (path: string): Promise<ScmRepository> =>
  invoke<ScmRepository>('scm_add_repository', { path });

export const scmRemoveRepository = (idOrPath: string): Promise<void> =>
  invoke('scm_remove_repository', { idOrPath });

export const scmPinRepository = (id: string, pinned: boolean): Promise<ScmRepository> =>
  invoke<ScmRepository>('scm_pin_repository', { id, pinned });

export const scmListAuthorizedRoots = async (): Promise<string[]> =>
  (await invoke<string[] | null>('scm_list_authorized_roots')) ?? [];

export const scmAuthorizeDirectory = (dir: string): Promise<ScmDiscoveryResult> =>
  invoke<ScmDiscoveryResult>('scm_authorize_directory', { dir });

export const scmRemoveAuthorizedDirectory = (dir: string): Promise<string[]> =>
  invoke<string[]>('scm_remove_authorized_directory', { dir });

export const scmCommitGraph = (params: {
  dir: string;
  branchFilter?: string;
  search?: string;
  includeMerges?: boolean;
  offset?: number;
  limit?: number;
}): Promise<ScmCommitGraphPage> =>
  invoke<ScmCommitGraphPage>('scm_commit_graph', params);

export const scmCommitDetail = (dir: string, sha: string): Promise<ScmCommitDetail> =>
  invoke<ScmCommitDetail>('scm_commit_detail', { dir, sha });

export const scmCommitFileDiff = (dir: string, sha: string, filePath: string): Promise<string> =>
  invoke<string>('scm_commit_file_diff', { dir, sha, filePath });

export const scmChangedFiles = (dir: string): Promise<ScmFileChange[]> =>
  invoke<ScmFileChange[]>('scm_changed_files', { dir });

export const scmFileDiff = (dir: string, path: string): Promise<ScmFileDiff> =>
  invoke<ScmFileDiff>('scm_file_diff', { dir, path });

export const scmApplyHunk = (
  dir: string,
  rawPatch: string,
  mode: 'stage' | 'unstage' | 'discard',
): Promise<void> => invoke('scm_apply_hunk', { dir, rawPatch, mode });

export const scmStageFile = (dir: string, path: string): Promise<void> =>
  invoke('scm_stage_file', { dir, path });

export const scmUnstageFile = (dir: string, path: string): Promise<void> =>
  invoke('scm_unstage_file', { dir, path });

export const scmStageAll = (dir: string): Promise<void> =>
  invoke('scm_stage_all', { dir });

export const scmUnstageAll = (dir: string): Promise<void> =>
  invoke('scm_unstage_all', { dir });

export const scmDiscardFile = (dir: string, path: string): Promise<void> =>
  invoke('scm_discard_file', { dir, path });

export const scmCommit = (dir: string, message: string, amend = false): Promise<string> =>
  invoke<string>('scm_commit', { dir, message, amend });

export const scmFetch = (dir: string, remote?: string): Promise<string> =>
  invoke<string>('scm_fetch', { dir, remote });

export const scmPull = (
  dir: string,
  remote?: string,
  branch?: string,
  rebase = false,
): Promise<string> => invoke<string>('scm_pull', { dir, remote, branch, rebase });

export const scmPush = (
  dir: string,
  remote?: string,
  branch?: string,
  forceWithLease = false,
  setUpstream = false,
): Promise<string> =>
  invoke<string>('scm_push', { dir, remote, branch, forceWithLease, setUpstream });

export const scmNavigationCounts = (dir: string): Promise<ScmNavigationCounts> =>
  invoke<ScmNavigationCounts>('scm_navigation_counts', { dir });

export const scmBranches = (dir: string): Promise<ScmBranchItem[]> =>
  invoke<ScmBranchItem[]>('scm_branches', { dir });

export const scmCreateBranch = (
  dir: string,
  name: string,
  fromRef?: string,
  checkout = true,
): Promise<void> => invoke('scm_create_branch', { dir, name, fromRef, checkout });

export const scmCheckout = (dir: string, target: string): Promise<void> =>
  invoke('scm_checkout', { dir, target });

export const scmDeleteBranch = (dir: string, name: string, force = false): Promise<void> =>
  invoke('scm_delete_branch', { dir, name, force });

export const scmRenameBranch = (dir: string, oldName: string, newName: string): Promise<void> =>
  invoke('scm_rename_branch', { dir, oldName, newName });

export const scmMergeBranch = (dir: string, branch: string, noFf = false): Promise<string> =>
  invoke<string>('scm_merge_branch', { dir, branch, noFf });

export const scmRebaseBranch = (dir: string, ontoBranch: string): Promise<string> =>
  invoke<string>('scm_rebase_branch', { dir, ontoBranch });

export const scmCherryPick = (dir: string, sha: string): Promise<string> =>
  invoke<string>('scm_cherry_pick', { dir, sha });

export const scmRevertCommit = (dir: string, sha: string): Promise<string> =>
  invoke<string>('scm_revert_commit', { dir, sha });

export const scmAbortOperation = (dir: string): Promise<string> =>
  invoke<string>('scm_abort_operation', { dir });

export const scmStashes = (dir: string): Promise<ScmStashItem[]> =>
  invoke<ScmStashItem[]>('scm_stashes', { dir });

export const scmStashSave = (
  dir: string,
  message: string,
  includeUntracked = false,
): Promise<void> => invoke('scm_stash_save', { dir, message, includeUntracked });

export const scmStashApply = (dir: string, index: number): Promise<void> =>
  invoke('scm_stash_apply', { dir, index });

export const scmStashPop = (dir: string, index: number): Promise<void> =>
  invoke('scm_stash_pop', { dir, index });

export const scmStashDrop = (dir: string, index: number): Promise<void> =>
  invoke('scm_stash_drop', { dir, index });

export const scmTags = (dir: string): Promise<ScmTagItem[]> =>
  invoke<ScmTagItem[]>('scm_tags', { dir });

export const scmCreateTag = (
  dir: string,
  name: string,
  target?: string,
  message?: string,
): Promise<void> => invoke('scm_create_tag', { dir, name, target, message });

export const scmDeleteTag = (dir: string, name: string): Promise<void> =>
  invoke('scm_delete_tag', { dir, name });

export const scmPushTag = (dir: string, name: string, remote?: string): Promise<string> =>
  invoke<string>('scm_push_tag', { dir, remote, name });

export const scmWorktrees = (dir: string): Promise<ScmWorktreeItem[]> =>
  invoke<ScmWorktreeItem[]>('scm_worktrees', { dir });

export const scmAddWorktree = (
  dir: string,
  path: string,
  branch?: string,
  createBranch = false,
): Promise<void> => invoke('scm_add_worktree', { dir, path, branch, createBranch });

export const scmRemoveWorktree = (
  dir: string,
  worktreePath: string,
  force = false,
): Promise<void> => invoke('scm_remove_worktree', { dir, worktreePath, force });

export const scmPruneWorktrees = (dir: string): Promise<void> =>
  invoke('scm_prune_worktrees', { dir });

export const scmRemotes = (dir: string): Promise<ScmRemoteItem[]> =>
  invoke<ScmRemoteItem[]>('scm_remotes', { dir });

export const scmAddRemote = (dir: string, name: string, url: string): Promise<void> =>
  invoke('scm_add_remote', { dir, name, url });

export const scmRemoveRemote = (dir: string, name: string): Promise<void> =>
  invoke('scm_remove_remote', { dir, name });

export const scmFileHistory = (
  dir: string,
  filePath: string,
  limit = 50,
): Promise<ScmFileHistoryEntry[]> =>
  invoke<ScmFileHistoryEntry[]>('scm_file_history', { dir, filePath, limit });

export const scmLineHistory = (
  dir: string,
  filePath: string,
  startLine: number,
  endLine: number,
  limit = 40,
): Promise<ScmFileHistoryEntry[]> =>
  invoke<ScmFileHistoryEntry[]>('scm_line_history', { dir, filePath, startLine, endLine, limit });

export const scmPreviousRevision = (
  dir: string,
  filePath: string,
  targetRev?: string,
): Promise<[string, string]> =>
  invoke<[string, string]>('scm_previous_revision', { dir, filePath, targetRev });

export const scmCompareBranches = (
  dir: string,
  baseRef: string,
  headRef: string,
): Promise<ScmBranchComparison> =>
  invoke<ScmBranchComparison>('scm_compare_branches', { dir, baseRef, headRef });

// ── Provider Connections & PRs ────────────────────────────────────────────────

export const scmListProviderConnections = async (): Promise<ScmProviderConnection[]> =>
  (await invoke<ScmProviderConnection[] | null>('scm_list_provider_connections')) ?? [];

export const scmDetectSshKeys = async (): Promise<string[]> =>
  (await invoke<string[] | null>('scm_detect_ssh_keys')) ?? [];

export const scmSaveProviderConnection = (params: {
  provider: ScmProviderKind;
  label: string;
  host: string;
  baseUrl?: string;
  authKind: ScmAuthKind;
  account?: string;
  secret?: string;
  sshKeyPath?: string;
  verify?: boolean;
}): Promise<ScmProviderConnection> =>
  invoke<ScmProviderConnection>('scm_save_provider_connection', params);

export const scmDeleteProviderConnection = (id: string): Promise<void> =>
  invoke('scm_delete_provider_connection', { id });

export const scmAuthStatus = (provider: ScmProviderKind, host: string): Promise<ScmAuthStatus> =>
  invoke<ScmAuthStatus>('scm_auth_status', { provider, host });

export const scmGithubOAuthConfig = (): Promise<GitHubOAuthConfig> =>
  invoke<GitHubOAuthConfig>('scm_github_oauth_config');

export const scmGithubOAuthSetConfig = (
  clientId: string,
  clientSecret?: string,
): Promise<GitHubOAuthConfig> =>
  invoke<GitHubOAuthConfig>('scm_github_oauth_set_config', {
    clientId,
    clientSecret: clientSecret ?? null,
  });

export const scmGithubOAuthClearConfig = (): Promise<GitHubOAuthConfig> =>
  invoke<GitHubOAuthConfig>('scm_github_oauth_clear_config');

export const scmGithubDeviceStart = (
  clientId: string,
  host?: string,
): Promise<ScmOAuthDeviceStart> =>
  invoke<ScmOAuthDeviceStart>('scm_github_device_start', { host, clientId });

export const scmGithubDevicePoll = (flowId: string): Promise<ScmProviderConnection | null> =>
  invoke<ScmProviderConnection | null>('scm_github_device_poll', { flowId });

export const scmCheckoutRemote = (
  dir: string,
  remoteBranch: string,
  localName?: string,
): Promise<void> =>
  invoke('scm_checkout_remote', {
    dir,
    remoteBranch,
    localName: localName ?? null,
  });

export const scmOriginLogin = (
  baseUrl: string,
  login: string,
  password: string,
): Promise<ScmProviderConnection> =>
  invoke<ScmProviderConnection>('scm_origin_login', { baseUrl, login, password });

export const scmListPullRequests = (
  state = 'open',
  useCacheOnly = false,
): Promise<ScmPullRequestSummary[]> =>
  invoke<ScmPullRequestSummary[]>('scm_list_pull_requests', { state, useCacheOnly });

export const scmGetPullRequest = (
  repoPath: string,
  number: number,
): Promise<ScmPullRequestDetail> =>
  invoke<ScmPullRequestDetail>('scm_get_pull_request', { repoPath, number });

export const scmCreatePullRequest = (input: {
  repoPath: string;
  title: string;
  body: string;
  headBranch: string;
  baseBranch: string;
  draft?: boolean;
}): Promise<ScmPullRequestSummary> =>
  invoke<ScmPullRequestSummary>('scm_create_pull_request', { input });

export const scmReviewPullRequest = (input: {
  repoPath: string;
  number: number;
  state: 'approve' | 'request_changes' | 'comment';
  body: string;
}): Promise<void> => invoke('scm_review_pull_request', { input });

export const scmCommentPullRequest = (input: {
  repoPath: string;
  number: number;
  body: string;
  path?: string;
  line?: number;
  side?: string;
  commitSha?: string;
}): Promise<void> => invoke('scm_comment_pull_request', { input });

export interface MergeProof {
  ready: boolean;
  reasons: string[];
  redFlags: string[];
  pendingChecks: string[];
  failingChecks: string[];
}

/** Independent proof for a PR: green checks, mergeable state, clean diff. */
export const scmMergeProof = (input: {
  repoPath: string;
  number: number;
}): Promise<MergeProof> => invoke('scm_merge_proof', { input });

export const scmMergePullRequest = (input: {
  repoPath: string;
  number: number;
  strategy: 'merge' | 'squash' | 'rebase';
  commitMessage?: string;
  /** Set only by a human-confirmed merge action. */
  force?: boolean;
}): Promise<void> => invoke('scm_merge_pull_request', { input });
