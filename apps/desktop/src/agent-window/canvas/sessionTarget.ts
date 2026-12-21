import type { ScmBranchItem, ScmWorktreeItem } from '../../lib/api/scm';

/** The branch and checkout facts the new-session context row can prove. */
export interface GitTargetFacts {
  status: 'idle' | 'loading' | 'ready' | 'error';
  branches: ScmBranchItem[];
  worktrees: ScmWorktreeItem[];
  dirtyCount: number;
  error: string | null;
}

export const EMPTY_GIT_FACTS: GitTargetFacts = {
  status: 'idle',
  branches: [],
  worktrees: [],
  dirtyCount: 0,
  error: null,
};

export function currentBranch(branches: ScmBranchItem[]): ScmBranchItem | null {
  return branches.find((branch) => branch.isCurrent && !branch.isRemote) ?? null;
}

/** A ready repo with branches but no current branch is on a detached HEAD. */
export function isDetachedHead(facts: GitTargetFacts): boolean {
  return facts.status === 'ready' && facts.branches.length > 0 && !currentBranch(facts.branches);
}

/** Local branches only; remote refs are readable but are not checkout targets. */
export function localBranches(branches: ScmBranchItem[]): ScmBranchItem[] {
  return branches.filter((branch) => !branch.isRemote);
}

function normalizePath(path: string): string {
  return path.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

/**
 * Branches another checkout already has open. Git refuses a second checkout of
 * the same branch, so the current-checkout menu treats these as read-only.
 */
export function occupiedBranches(
  worktrees: ScmWorktreeItem[],
  projectPath: string | null,
): Map<string, string> {
  const here = projectPath ? normalizePath(projectPath) : null;
  const occupied = new Map<string, string>();
  for (const worktree of worktrees) {
    if (!worktree.branch) continue;
    if (here && normalizePath(worktree.path) === here) continue;
    occupied.set(worktree.branch, worktree.path);
  }
  return occupied;
}

/** Other worktrees are worth naming in the menu, but not the current one. */
export function otherWorktrees(
  worktrees: ScmWorktreeItem[],
  projectPath: string | null,
): ScmWorktreeItem[] {
  const here = projectPath ? normalizePath(projectPath) : null;
  return worktrees.filter(
    (worktree) => !worktree.prunable && !(here && normalizePath(worktree.path) === here),
  );
}

export interface SwitchBlock {
  code: 'current' | 'dirty' | 'occupied' | 'detached' | 'not-git' | null;
  reason: string | null;
}

/**
 * Whether clicking a branch may change the real checkout. Dirty trees and
 * branches open in another worktree are refused before git is called; the UI
 * offers the new-worktree path instead of forcing a checkout.
 */
export function checkoutBlock(
  branch: ScmBranchItem,
  facts: GitTargetFacts,
  occupied: Map<string, string>,
): SwitchBlock {
  if (facts.status !== 'ready') {
    return { code: 'not-git', reason: 'Branch switching needs a Git repository.' };
  }
  if (branch.isCurrent) return { code: 'current', reason: null };
  const elsewhere = occupied.get(branch.name);
  if (elsewhere) {
    return {
      code: 'occupied',
      reason: `Already checked out in ${elsewhere}. Use a new worktree for that branch.`,
    };
  }
  if (facts.dirtyCount > 0) {
    return {
      code: 'dirty',
      reason: `${facts.dirtyCount} uncommitted change${facts.dirtyCount === 1 ? '' : 's'} in this checkout. Commit or stash first, or use a new worktree.`,
    };
  }
  return { code: null, reason: null };
}

export function dirtyLabel(count: number): string | null {
  if (count <= 0) return null;
  return count === 1 ? '1 uncommitted change' : `${count} uncommitted changes`;
}
