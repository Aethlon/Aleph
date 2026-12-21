import { harnessWorktreeCreate } from '../../lib/api/worktree';

/**
 * Worktree creation is a submit-time decision, not a typing-time one.
 *
 * The new-session surface must never slide from "new worktree" to "your
 * current checkout" because git failed: that changes where every tool writes
 * without the user asking. This helper keeps the outcome explicit so the view
 * can stop, restore the draft and show the git error instead.
 */
export type WorktreeLaunch =
  | { status: 'off' }
  | { status: 'created'; worktree: string; branch: string }
  | { status: 'failed'; message: string };

const MAX_DETAIL = 220;

/** One readable line from a Tauri/git error, bounded for the inline notice. */
export function describeWorktreeFailure(cause: unknown): string {
  const detail = (cause instanceof Error ? cause.message : String(cause ?? ''))
    .replace(/\s+/g, ' ')
    .trim();
  if (!detail) return 'Git did not return a reason.';
  return detail.length > MAX_DETAIL ? `${detail.slice(0, MAX_DETAIL - 1)}…` : detail;
}

export async function createSessionWorktree(
  threadId: string,
  projectDir: string,
  enabled: boolean,
  baseRef?: string | null,
): Promise<WorktreeLaunch> {
  if (!enabled) return { status: 'off' };
  try {
    const worktree = await harnessWorktreeCreate(threadId, projectDir, baseRef ?? undefined);
    return { status: 'created', worktree: worktree.worktree_dir, branch: worktree.branch };
  } catch (cause) {
    return { status: 'failed', message: describeWorktreeFailure(cause) };
  }
}
