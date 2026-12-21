import { invoke } from '../transport';

/**
 * Per-thread isolated checkouts.
 *
 * The backend owns the mapping so a thread can be resolved before its first
 * session exists (and after a restart). Only the agent window calls these;
 * the IDE keeps its normal checkout.
 */

export interface ThreadWorktree {
  thread_id: string;
  project_dir: string;
  worktree_dir: string;
  branch: string;
  base_ref: string;
  base_sha: string;
  created_at_ms: number;
  exists: boolean;
}

export interface ThreadDiffFile {
  path: string;
  status: 'added' | 'modified' | 'deleted' | 'renamed' | 'copied';
  additions: number;
  deletions: number;
}

export interface ThreadDiff {
  thread_id: string;
  worktree_dir: string;
  branch: string;
  base_ref: string;
  base_sha: string;
  files: ThreadDiffFile[];
  truncated: boolean;
}

export interface ThreadDiffPatch {
  path: string;
  patch: string;
  binary: boolean;
  truncated: boolean;
}

/** A PR description generated from the complete thread diff, not the UI cap. */
export interface ThreadPrBody {
  body: string;
  file_count: number;
  commit_count: number;
  includes_uncommitted: boolean;
}

export interface ReviewDiagnostic {
  kind: string;
  file: string | null;
  line: number | null;
  col: number | null;
  code: string | null;
  message: string;
  source: string;
}

export interface ReviewChecks {
  success: boolean;
  errors: ReviewDiagnostic[];
  warnings: ReviewDiagnostic[];
  raw_output: string;
}

export interface MergeConflictFile {
  path: string;
  regions: number;
}

export interface MergeBackResult {
  status: 'merged' | 'conflicted' | string;
  strategy: 'merge' | 'rebase' | string;
  branch: string;
  base_branch: string;
  conflicts: MergeConflictFile[];
  conflict_location: 'project' | 'worktree' | null;
  worktree_removed: boolean;
  branch_deleted: boolean;
  head: string | null;
  warning: string | null;
}

export async function harnessWorktreeCreate(
  threadId: string,
  projectDir: string,
  baseRef?: string,
): Promise<ThreadWorktree> {
  return invoke<ThreadWorktree>('harness_worktree_create', {
    threadId,
    projectDir,
    baseRef: baseRef ?? null,
  });
}

export async function harnessWorktreeGet(threadId: string): Promise<ThreadWorktree | null> {
  return invoke<ThreadWorktree | null>('harness_worktree_get', { threadId });
}

export async function harnessWorktreeList(projectDir?: string): Promise<ThreadWorktree[]> {
  return invoke<ThreadWorktree[]>('harness_worktree_list', {
    projectDir: projectDir ?? null,
  });
}

export async function harnessWorktreeRemove(threadId: string, force?: boolean): Promise<void> {
  return invoke<void>('harness_worktree_remove', {
    threadId,
    force: force ?? false,
  });
}

/** Base commit → current worktree, including uncommitted and untracked files. */
export async function harnessThreadDiff(threadId: string): Promise<ThreadDiff> {
  return invoke<ThreadDiff>('harness_thread_diff', { threadId });
}

export async function harnessThreadDiffFile(
  threadId: string,
  path: string,
): Promise<ThreadDiffPatch> {
  return invoke<ThreadDiffPatch>('harness_thread_diff_file', { threadId, path });
}

/** Generate a PR body from every changed file, commit and dirty-tree state. */
export async function harnessThreadPrBody(
  threadId: string,
  title?: string,
): Promise<ThreadPrBody> {
  return invoke<ThreadPrBody>('harness_thread_pr_body', {
    threadId,
    title: title?.trim() ? title.trim() : null,
  });
}

/** Build/test/lint checks in the thread's checkout. */
export async function harnessReviewChecks(
  threadId: string,
  projectDir: string,
  profile: 'build' | 'test' | 'full' | 'syntax' = 'build',
): Promise<ReviewChecks> {
  return invoke<ReviewChecks>('harness_review_checks', {
    threadId,
    projectDir,
    profile,
  });
}

/** Merge or rebase the thread branch into its base, optionally cleaning up. */
export async function harnessWorktreeMergeBack(
  threadId: string,
  baseBranch: string,
  strategy: 'merge' | 'rebase' = 'merge',
  cleanup = true,
  deleteBranch = true,
): Promise<MergeBackResult> {
  return invoke<MergeBackResult>('harness_worktree_merge_back', {
    threadId,
    baseBranch,
    strategy,
    cleanup,
    deleteBranch,
  });
}

export async function harnessWorktreeAbortMerge(
  threadId: string,
  strategy: 'merge' | 'rebase' = 'merge',
): Promise<void> {
  return invoke<void>('harness_worktree_abort_merge', {
    threadId,
    strategy,
  });
}

/** Finish an in-progress merge/rebase after the conflicts were resolved. */
export async function harnessWorktreeContinueMerge(
  threadId: string,
  baseBranch: string,
  strategy: 'merge' | 'rebase' = 'merge',
  cleanup = true,
  deleteBranch = true,
): Promise<MergeBackResult> {
  return invoke<MergeBackResult>('harness_worktree_continue_merge', {
    threadId,
    baseBranch,
    strategy,
    cleanup,
    deleteBranch,
  });
}
