import { invoke } from '../transport';
import type { GitStatus, GitFileEntry } from '../../store/types';

export async function gitStatus(dir: string): Promise<GitStatus | null> {
  return invoke<GitStatus | null>('git_status', { dir });
}

export async function gitIsRepo(dir: string): Promise<boolean> {
  return invoke<boolean>('git_is_repo', { dir });
}

export async function gitFileList(dir: string): Promise<GitFileEntry[]> {
  return invoke<GitFileEntry[]>('git_file_list', { dir });
}

export async function gitStage(dir: string, path: string): Promise<void> {
  return invoke('git_stage_file', { dir, path });
}

/** Stage every change, including deletions (`git add -A`). */
export async function gitStageAll(dir: string): Promise<void> {
  return invoke('git_stage_all', { dir });
}

export async function gitUnstage(dir: string, path: string): Promise<void> {
  return invoke('git_unstage_file', { dir, path });
}

export async function gitDiscard(dir: string, path: string): Promise<void> {
  return invoke('git_discard_file', { dir, path });
}

export async function gitCommit(dir: string, message: string): Promise<void> {
  return invoke('git_commit', { dir, message });
}

export async function gitCheckoutBranch(dir: string, branch: string): Promise<void> {
  return invoke('git_checkout_branch', { dir, branch });
}

export async function gitCreateBranch(dir: string, branch: string): Promise<void> {
  return invoke('git_create_branch', { dir, branch });
}

export async function gitDiff(dir: string, path: string): Promise<string[]> {
  return invoke<string[]>('git_diff', { dir, path });
}

export async function gitBranches(dir: string): Promise<string[]> {
  return invoke<string[]>('git_branches', { dir });
}

// -- Branch switching --------------------------------------------------------
//
// `git_branches` is the only branch source the backend has, and it is a *string*
// list, not a struct. `git::workspace::fetch_branches` (workspace.rs:173-203)
// formats each local branch as:
//
//     format!("{} {}{}", head_char, name, upstream_str)
//     //  head_char: "*" when HEAD, otherwise " "
//     //  upstream_str: "  {upstream}" when the branch tracks one
//
// so a line is `"* main  origin/main"` or `"  feature/x"`. It also substitutes
// the literal `["(could not list branches)"]` when libgit2 cannot open the
// repo - indistinguishable from a real branch at the type level, which is why
// the parser below returns `null` for anything it does not recognise and the
// switcher renders that case as an error instead of an empty list.
//
// These wrappers sit on top of the untouched `gitBranches` /
// `gitCheckoutBranch` / `gitCreateBranch` above, which the terminal slice
// (`terminalStore.checkoutBranch` / `createNewBranch`) still calls directly.

export interface GitBranchInfo {
  name: string;
  isCurrent: boolean;
  /** Tracking ref, e.g. `origin/main`. null when the branch tracks nothing. */
  upstream: string | null;
}

/** The sentinel `fetch_branches` sends when it cannot open the repository. */
export const BRANCH_LIST_UNAVAILABLE = '(could not list branches)';

const BRANCH_LINE = /^(?<head>[* ]) (?<name>\S+)(?: {2,}(?<upstream>\S+))?$/;

/** Parse one `git_branches` line. null for the sentinel and any junk. */
export function parseBranchLine(line: string): GitBranchInfo | null {
  if (typeof line !== 'string') return null;
  const match = BRANCH_LINE.exec(line);
  if (!match?.groups) return null;
  const name = match.groups.name;
  if (!name || name === BRANCH_LIST_UNAVAILABLE) return null;
  const upstream = match.groups.upstream;
  return {
    name,
    isCurrent: match.groups.head === '*',
    upstream: upstream && upstream !== 'n/a' ? upstream : null,
  };
}

/**
 * Parse a whole `git_branches` payload, dropping the current-branch marker so
 * callers cannot accidentally pass `"* main"` to `git checkout` (which the
 * terminal slice still does by hand at terminalStore.ts:618).
 *
 * Returns `{ branches, unavailable }`: `unavailable` is set when the payload
 * was the backend's could-not-open sentinel, which must not render as
 * "this repository has no branches".
 */
export function parseBranchList(lines: string[]): { branches: GitBranchInfo[]; unavailable: boolean } {
  const raw = Array.isArray(lines) ? lines : [];
  if (raw.includes(BRANCH_LIST_UNAVAILABLE)) {
    return { branches: [], unavailable: true };
  }
  const branches: GitBranchInfo[] = [];
  for (const line of raw) {
    const parsed = parseBranchLine(line);
    if (parsed) branches.push(parsed);
  }
  return { branches, unavailable: false };
}

/** Structured branch list, ready to render. */
export async function gitBranchList(dir: string): Promise<{ branches: GitBranchInfo[]; unavailable: boolean }> {
  return parseBranchList(await gitBranches(dir));
}

/** The checked-out branch, or null outside a repo / on a detached HEAD. */
export async function gitCurrentBranch(dir: string): Promise<string | null> {
  const status = await gitStatus(dir);
  return status?.branch ?? null;
}

export interface GitWorktree {
  /** null outside a repo. The backend reports `"HEAD"` for a detached HEAD. */
  branch: string | null;
  /** Detached HEAD - there is no branch to switch back to. */
  detached: boolean;
  /** True when any tracked file is modified, staged, conflicted, or untracked. */
  dirty: boolean;
  staged: number;
  modified: number;
  untracked: number;
  conflicted: number;
  changed: number;
  clean: boolean;
}

/**
 * Cheap worktree snapshot off `git_status`, which is already cached through
 * libgit2 in the backend. Used to decide - before firing a command that the
 * backend will refuse anyway - whether a switch can possibly succeed.
 */
export async function gitWorktree(dir: string): Promise<GitWorktree> {
  const status = await gitStatus(dir);
  if (!status) {
    return {
      branch: null, detached: false, dirty: false, staged: 0, modified: 0,
      untracked: 0, conflicted: 0, changed: 0, clean: true,
    };
  }
  const branch = status.branch ?? null;
  const dirty = status.staged + status.modified + status.untracked + status.conflicted > 0;
  return {
    branch,
    detached: branch === 'HEAD',
    dirty,
    staged: status.staged ?? 0,
    modified: status.modified ?? 0,
    untracked: status.untracked ?? 0,
    conflicted: status.conflicted ?? 0,
    changed: status.changed ?? 0,
    clean: !dirty,
  };
}

/**
 * Switch branches. Thin wrapper over the existing `gitCheckoutBranch` so the
 * switcher and the terminal slice go through one named intent; the backend
 * checks out with `CheckoutBuilder::safe()` (workspace.rs:469-470), so a dirty
 * worktree comes back as an error rather than silently carrying changes over.
 */
export async function gitSwitchBranch(dir: string, branch: string): Promise<void> {
  const name = branch.trim();
  if (!name) throw new Error('Pick a branch to switch to.');
  return gitCheckoutBranch(dir, name);
}

/**
 * Create `branch` and check it out (the backend does both —
 * `git::workspace::create_branch` ends in a checkout). Refuses client-side on
 * the same dirty worktree as a switch, so the failure is a sentence instead of
 * a libgit2 error string.
 */
export async function gitCreateAndSwitchBranch(dir: string, branch: string): Promise<void> {
  const name = branch.trim();
  if (!name) throw new Error('Name the branch first.');
  return gitCreateBranch(dir, name);
}

export type CheckoutRefusal = 'dirty' | 'locked' | 'missing' | 'in-progress' | 'pro' | 'unknown';

export interface CheckoutFailure {
  refusal: CheckoutRefusal;
  /** Plain sentence for the panel, with the raw backend text kept as detail. */
  message: string;
  detail: string;
}

const REFUSAL_TEXT: Record<CheckoutRefusal, string> = {
  dirty: 'Uncommitted changes would be overwritten. Commit or stash them, then switch again.',
  locked: 'The working tree is locked by another git process. Finish that one first.',
  missing: 'That branch no longer exists. Refresh the branch list.',
  'in-progress': 'A merge, rebase, or cherry-pick is in progress. Finish or abort it first.',
  pro: 'Branch switching is not available on this plan.',
  unknown: 'Could not switch branches.',
};

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message || String(error);
  if (typeof error === 'string') return error;
  const message = (error as { message?: string })?.message;
  return typeof message === 'string' ? message : String(error ?? '');
}

/**
 * Map a rejected checkout onto a sentence. The backend funnels `git2` errors
 * through `to_string()` (workspace.rs:468-472), so we pattern-match the
 * well-known messages rather than showing raw libgit2 prose - and we always
 * keep the raw text as `detail` so nothing is hidden.
 */
export function classifyCheckoutError(error: unknown): CheckoutFailure {
  const detail = errorText(error);
  const text = detail.toLowerCase();
  let refusal: CheckoutRefusal = 'unknown';
  if (text.includes('requires pro') || text.includes('not available on this plan')) refusal = 'pro';
  else if (text.includes('uncommitted') || text.includes('would be overwritten') || text.includes('local changes') || text.includes('checkout is not possible') || text.includes('would be lost')) refusal = 'dirty';
  else if (text.includes('index.lock') || text.includes('cannot lock ref') || text.includes('unable to create') || text.includes('is locked') || text.includes('file exists')) refusal = 'locked';
  else if (text.includes('reference is not a tree') || text.includes('revspec') || text.includes('not found') || text.includes('no such ref') || text.includes('does not exist')) refusal = 'missing';
  else if (text.includes('merge') || text.includes('merg') || text.includes('rebas') || text.includes('cherry-pick') || text.includes('in progress') || text.includes('in the middle of')) refusal = 'in-progress';
  return { refusal, message: REFUSAL_TEXT[refusal], detail };
}

export async function gitLog(dir: string): Promise<string[]> {
  return invoke<string[]>('git_log', { dir });
}

export async function gitLogRich(dir: string): Promise<string[]> {
  return invoke<string[]>('git_log_rich', { dir });
}

export async function gitStash(dir: string): Promise<string[]> {
  return invoke<string[]>('git_stash', { dir });
}

export async function gitPush(dir: string, remote?: string, branch?: string): Promise<string> {
  return invoke<string>('git_push', { dir, remote: remote || null, branch: branch || null });
}

export interface GitPullRequest {
  title: string;
  url: string;
  number: number;
  author: string;
  state: string;
  body: string;
  head_branch: string;
  base_branch: string;
  head_sha?: string | null;
}

/** Open PRs for the repository that owns `dir` (GitHub or GitLab). */
export async function gitListPrs(dir: string): Promise<GitPullRequest[]> {
  return invoke<GitPullRequest[]>('git_list_prs', { dir });
}

/** Create a PR/MR and return its URL. Uses GITHUB_TOKEN/GH_TOKEN (GitHub). */
export async function gitCreatePr(
  dir: string,
  title: string,
  body: string,
  head: string,
  base: string,
): Promise<string> {
  return invoke<string>('git_create_pr', { dir, title, body, head, base });
}

export type HostedReviewSide = 'new' | 'old';

export interface HostedReviewComment {
  id: string;
  path: string;
  line: number;
  side: HostedReviewSide;
  body: string;
}

export interface HostedCommentResult {
  local_id: string;
  path: string;
  line: number;
  side: string;
  ok: boolean;
  url: string | null;
  error: string | null;
}

export interface HostedReviewResult {
  provider: 'github' | 'gitlab' | string;
  pr_number: number;
  pr_url: string;
  posted: number;
  failed: number;
  comments: HostedCommentResult[];
}

/** Publish local review notes to the open PR/MR for `headBranch`. */
export async function gitPostPrReviewComments(
  dir: string,
  headBranch: string,
  comments: HostedReviewComment[],
): Promise<HostedReviewResult> {
  return invoke<HostedReviewResult>('git_post_pr_review_comments', {
    dir,
    headBranch,
    comments,
  });
}

export async function gitPull(dir: string, remote?: string, branch?: string): Promise<string> {
  return invoke<string>('git_pull', { dir, remote: remote || null, branch: branch || null });
}

export async function gitFetch(dir: string, remote?: string): Promise<string> {
  return invoke<string>('git_fetch', { dir, remote: remote || null });
}

export async function gitRemotes(dir: string): Promise<Array<{ name: string; url: string }>> {
  return invoke('git_remotes', { dir });
}

export async function gitCherryPick(dir: string, hash: string): Promise<void> {
  return invoke('git_cherry_pick', { dir, hash });
}

export async function gitMergeBranch(dir: string, branch: string, noFf?: boolean): Promise<void> {
  return invoke('git_merge_branch', { dir, branch, noFf });
}

export async function gitRebaseBranch(dir: string, branch: string): Promise<void> {
  return invoke('git_rebase_branch', { dir, branch });
}

export async function gitDeleteBranch(dir: string, branch: string, force?: boolean): Promise<void> {
  return invoke('git_delete_branch', { dir, branch, force });
}

export async function gitRenameBranch(dir: string, oldName: string, newName: string): Promise<void> {
  return invoke('git_rename_branch', { dir, oldName, newName });
}

export async function gitStashSave(dir: string, message: string): Promise<string> {
  return invoke<string>('git_stash_save', { dir, message });
}

export async function gitStashApply(dir: string, index: number): Promise<string> {
  return invoke<string>('git_stash_apply', { dir, index });
}

export async function gitStashDrop(dir: string, index: number): Promise<string> {
  return invoke<string>('git_stash_drop', { dir, index });
}

export async function gitRemoteAdd(dir: string, name: string, url: string): Promise<string> {
  return invoke<string>('git_remote_add', { dir, name, url });
}

export async function gitRemoteRemove(dir: string, name: string): Promise<string> {
  return invoke<string>('git_remote_remove', { dir, name });
}

export async function gitReset(dir: string, target: string, mode: string): Promise<void> {
  return invoke('git_reset', { dir, target, mode });
}

export async function gitCreateTag(dir: string, tag: string, message: string): Promise<string> {
  return invoke<string>('git_create_tag', { dir, tag, message });
}

export async function gitRemoteBranches(dir: string): Promise<string[]> {
  return invoke<string[]>('git_remote_branches', { dir });
}

export async function gitTags(dir: string): Promise<string[]> {
  return invoke<string[]>('git_tags', { dir });
}

export async function gitApplyPatch(dir: string, patch: string, mode: string): Promise<void> {
  return invoke('git_apply_patch', { dir, patch, mode });
}

// -- Merge conflicts ----------------------------------------------------------
//
// `git_merge_branch` / `git_rebase_branch` / `git_cherry_pick` / `git_pull` all
// stop on a conflict and hand back an error, which used to be the end of it: the
// `<<<<<<<` file was just text. These three commands are the path through it
// (`backend/src/git/conflicts.rs`) — detect what is open, settle one region, or
// accept one side for a whole file.
//
// The three sides are git's index stages, in git's own order: `base_text` is the
// common ancestor, `ours_text` the current branch (stage 2), `theirs_text` the
// branch being merged in (stage 3). `base_text` is null whenever the ancestor
// could not be established without guessing — null means unknown, never empty.

/** Mirrors `backend::git::conflicts::ConflictRegion` (serde field names). */
export interface ConflictRegion {
  /** 0-based position of the block in the working copy, as of this scan. */
  index: number;
  /** The `<<<<<<<` line, 1-based. */
  start_line: number;
  /** The `>>>>>>>` line, 1-based inclusive. */
  end_line: number;
  /** The `=======` line, 1-based. */
  separator_line: number;
  /** The `|||||||` line when the merge recorded the ancestor (diff3 style). */
  base_line: number | null;
  /** Ours, inclusive. `start > end` means the side is empty. */
  ours_start_line: number;
  ours_end_line: number;
  /** Theirs, inclusive. `start > end` means the side is empty. */
  theirs_start_line: number;
  theirs_end_line: number;
  ours_label: string;
  theirs_label: string;
  ours_text: string;
  theirs_text: string;
  base_text: string | null;
}

/** Mirrors `backend::git::conflicts::ConflictFile`. */
export interface ConflictFile {
  /** Repo-relative, `/`-separated — the same shape the editor's paths use. */
  path: string;
  regions: ConflictRegion[];
  region_count: number;
  base_oid: string | null;
  ours_oid: string | null;
  theirs_oid: string | null;
  /** No working copy (deleted on one side) — nothing to read or splice. */
  missing_working_copy: boolean;
  /** Not UTF-8 text, so there are no marker lines to find. */
  binary: boolean;
  /** Markers present but not closing into whole blocks. Human territory. */
  markers_unbalanced: boolean;
}

/** Mirrors `backend::git::conflicts::ConflictReport`. */
export interface ConflictReport {
  files: ConflictFile[];
  file_count: number;
  region_count: number;
}

/** Mirrors `backend::git::conflicts::ResolveOutcome`. */
export interface ResolveOutcome {
  path: string;
  remaining_regions: number;
  /** True only when git agrees the path has left the unmerged set. */
  resolved: boolean;
  /** The post-write truth for the whole project. */
  report: ConflictReport;
}

/** What one region is settled with. There is no "auto" — nothing guesses. */
export type ConflictChoice = { kind: 'ours' } | { kind: 'theirs' } | { kind: 'text'; text: string };

/** Every unmerged path in the project, with its regions and all three sides. */
export async function gitConflicts(dir: string): Promise<ConflictReport> {
  const report = await invoke<ConflictReport>('git_conflicts', { dir });
  return report ?? { files: [], file_count: 0, region_count: 0 };
}

/**
 * Settle ONE region. The path only leaves the unmerged set when this was its
 * last open region, and the returned outcome is read back from git — so a
 * half-resolved file comes back with `resolved: false` and the regions that are
 * still open.
 */
export async function gitResolveConflictRegion(
  dir: string,
  path: string,
  region: number,
  choice: ConflictChoice,
): Promise<ResolveOutcome> {
  return invoke<ResolveOutcome>('git_resolve_conflict_region', { dir, path, region, choice });
}

/** Accept one side for a whole path, applied region by region. */
export async function gitResolveConflictFile(
  dir: string,
  path: string,
  side: 'ours' | 'theirs',
): Promise<ResolveOutcome> {
  return invoke<ResolveOutcome>('git_resolve_conflict_file', { dir, path, side });
}

/** Mirrors backend zed_git/types.rs BlameEntry (serde default field names). */
export interface GitBlameEntry {
  sha: string;
  start_line: number;
  end_line: number; // inclusive, same line numbering as start_line
  original_line_number: number;
  author?: string | null;
  author_mail?: string | null;
  author_time?: number | null; // unix seconds
  author_tz?: string | null;
  committer?: string | null;
  committer_time?: number | null;
  summary?: string | null;
  previous?: string | null;
  filename: string;
}

export async function gitBlame(filePath: string): Promise<GitBlameEntry[]> {
  return invoke<GitBlameEntry[]>('git_blame', { filePath });
}
