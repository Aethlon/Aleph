import { describe, expect, it } from 'vitest';
import {
  checkoutBlock,
  currentBranch,
  EMPTY_GIT_FACTS,
  isDetachedHead,
  occupiedBranches,
  otherWorktrees,
  type GitTargetFacts,
} from '../sessionTarget';
import type { ScmBranchItem, ScmWorktreeItem } from '../../../lib/api/scm';

function branch(name: string, isCurrent = false): ScmBranchItem {
  return {
    name,
    fullName: `refs/heads/${name}`,
    isCurrent,
    isRemote: false,
    upstream: null,
    ahead: 0,
    behind: 0,
    targetSha: 'abc',
    lastCommitSummary: '',
    lastCommitTime: 1,
  };
}

function facts(overrides: Partial<GitTargetFacts> = {}): GitTargetFacts {
  return {
    ...EMPTY_GIT_FACTS,
    status: 'ready',
    branches: [branch('main', true), branch('dev')],
    ...overrides,
  };
}

const WORKTREES: ScmWorktreeItem[] = [
  { path: 'C:/work/haru', branch: 'main', headSha: 'a', isMain: true, locked: false, prunable: false },
  { path: 'C:/work/wt/dev', branch: 'dev', headSha: 'b', isMain: false, locked: false, prunable: false },
];

describe('session target facts', () => {
  it('finds the current branch and detects detached HEAD', () => {
    expect(currentBranch(facts().branches)?.name).toBe('main');
    expect(isDetachedHead(facts({ branches: [branch('dev')] }))).toBe(true);
  });

  it('marks branches held by another worktree and excludes this checkout', () => {
    const occupied = occupiedBranches(WORKTREES, 'C:/work/haru');
    expect(occupied.get('dev')).toBe('C:/work/wt/dev');
    expect(occupied.has('main')).toBe(false);
    expect(otherWorktrees(WORKTREES, 'C:/work/haru')).toHaveLength(1);
  });

  it('refuses a dirty checkout switch but allows the current branch', () => {
    const dirty = facts({ dirtyCount: 2 });
    expect(checkoutBlock(branch('dev'), dirty, new Map()).code).toBe('dirty');
    expect(checkoutBlock(branch('main', true), dirty, new Map()).code).toBe('current');
  });

  it('refuses a branch already checked out elsewhere', () => {
    const block = checkoutBlock(branch('dev'), facts(), occupiedBranches(WORKTREES, 'C:/work/haru'));
    expect(block.code).toBe('occupied');
    expect(block.reason).toContain('C:/work/wt/dev');
  });

  it('allows a clean, unoccupied switch', () => {
    expect(checkoutBlock(branch('dev'), facts(), new Map()).code).toBeNull();
  });
});
