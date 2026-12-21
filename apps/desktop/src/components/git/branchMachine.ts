// Branch-switcher state machine - pure, so the refusal rules are assertable
// without a Tauri runtime, a git repository, or a DOM.
//
// The rule that matters: a switch is refused *before* any command is fired when
// the worktree is dirty, and the refusal leaves `pending` null. The component
// only calls `gitSwitchBranch` in response to `pending` becoming `'switch'`, so
// "refused" and "attempted" are structurally different states - a refusal can
// never be laundered into a rejected promise.
//
// The refusal is deliberately conservative. Git itself will happily carry
// uncommitted changes across a switch when the affected files are identical on
// both branches; the backend (`git::workspace::checkout_branch`, workspace.rs:
// 469-470) uses `CheckoutBuilder::safe()` and rejects when anything would be
// overwritten. Rather than fire a command whose outcome depends on which files
// differ, the switcher asks for a clean tree first and names the counts.
//
// Creating a branch is *not* refused on a dirty tree: the backend creates at
// HEAD and then checks out, which rewrites no file, so there is nothing to lose.
// If the backend still refuses, `classifyCheckoutError` routes it into the same
// 'dirty' failure the switcher would have raised itself.
import type { CheckoutFailure, CheckoutRefusal, GitBranchInfo, GitWorktree } from '../../lib/api/git';

export type BranchRefusal =
  | CheckoutRefusal
  | 'same-branch'
  | 'no-selection'
  | 'invalid-name'
  | 'unavailable';

export interface BranchFailure {
  refusal: BranchRefusal;
  message: string;
  detail?: string;
}

export interface BranchState {
  status: 'idle' | 'loading' | 'ready' | 'error';
  branches: GitBranchInfo[];
  current: string | null;
  selected: string | null;
  draft: string;
  /** The command currently in flight. null means "nothing was attempted". */
  pending: 'switch' | 'create' | null;
  failure: BranchFailure | null;
  worktree: GitWorktree | null;
  /** The backend's "could not open the repository" sentinel was returned. */
  unavailable: boolean;
}

export const INITIAL_BRANCH_STATE: BranchState = {
  status: 'idle',
  branches: [],
  current: null,
  selected: null,
  draft: '',
  pending: null,
  failure: null,
  worktree: null,
  unavailable: false,
};

export type BranchAction =
  | { type: 'load' }
  | { type: 'worktree'; worktree: GitWorktree | null }
  | { type: 'loaded'; branches: GitBranchInfo[]; unavailable?: boolean }
  | { type: 'failed'; message: string }
  | { type: 'select'; name: string }
  | { type: 'draft'; value: string }
  | { type: 'switch' }
  | { type: 'create' }
  | { type: 'switched'; branch: string }
  | { type: 'created'; branch: string }
  | { type: 'refused'; failure: CheckoutFailure | BranchFailure }
  | { type: 'dismiss' };

/** Plain sentence naming what is in the way, so the fix is obvious. */
export function describeDirtyWorktree(worktree: GitWorktree | null): string {
  if (!worktree || !worktree.dirty) return '';
  const parts: string[] = [];
  if (worktree.staged) parts.push(`${worktree.staged} staged`);
  if (worktree.modified) parts.push(`${worktree.modified} modified`);
  if (worktree.untracked) parts.push(`${worktree.untracked} untracked`);
  if (worktree.conflicted) parts.push(`${worktree.conflicted} conflicted`);
  const total = worktree.staged + worktree.modified + worktree.untracked + worktree.conflicted;
  // `changed` is the backend's own count and includes anything the individual
  // buckets do not break out, so it is the fallback rather than a second source
  // of truth that could disagree with the sum.
  const files = total || worktree.changed;
  const noun = `${files} uncommitted ${files === 1 ? 'file' : 'files'}`;
  const breakdown = parts.length ? ` (${parts.join(', ')})` : '';
  return `Switching branches is refused: ${noun}${breakdown}. Commit, stash, or discard them first.`;
}

function failure(refusal: BranchRefusal, message: string, detail?: string): BranchFailure {
  return detail ? { refusal, message, detail } : { refusal, message };
}

export function branchReducer(state: BranchState, action: BranchAction): BranchState {
  switch (action.type) {
    case 'load':
      return { ...state, status: 'loading', failure: null };

    case 'worktree':
      return { ...state, worktree: action.worktree };

    case 'loaded': {
      const branches = action.branches ?? [];
      const current = branches.find((b) => b.isCurrent)?.name ?? state.current;
      const selected =
        state.selected && branches.some((b) => b.name === state.selected) ? state.selected : null;
      return {
        ...state,
        status: 'ready',
        branches,
        current,
        selected,
        unavailable: action.unavailable === true,
        failure: null,
      };
    }

    case 'failed':
      return { ...state, status: 'error', pending: null, failure: failure('unknown', action.message) };

    case 'select': {
      if (state.status === 'loading') return state;
      return { ...state, selected: action.name, failure: null };
    }

    case 'draft':
      return { ...state, draft: action.value, failure: null };

    case 'switch': {
      if (state.pending) return state;
      if (!state.selected) {
        return { ...state, failure: failure('no-selection', 'Pick a branch to switch to.') };
      }
      if (state.selected === state.current) {
        return {
          ...state,
          failure: failure('same-branch', `Already on ${state.selected}.`),
        };
      }
      if (state.worktree?.dirty) {
        // The refusal path: `pending` stays null, so no command is fired.
        return { ...state, pending: null, failure: failure('dirty', describeDirtyWorktree(state.worktree)) };
      }
      return { ...state, pending: 'switch', failure: null };
    }

    case 'create': {
      if (state.pending) return state;
      const name = state.draft.trim();
      if (!name) {
        return { ...state, failure: failure('invalid-name', 'Name the branch first.') };
      }
      if (/\s/.test(name)) {
        return { ...state, failure: failure('invalid-name', 'Git branch names cannot contain spaces.') };
      }
      if (state.branches.some((b) => b.name === name)) {
        return {
          ...state,
          failure: failure('invalid-name', `${name} already exists. Pick a different name.`),
        };
      }
      return { ...state, pending: 'create', failure: null };
    }

    case 'switched':
      return {
        ...state,
        pending: null,
        current: action.branch,
        selected: action.branch,
        status: 'ready',
        failure: null,
        branches: state.branches.map((b) => ({ ...b, isCurrent: b.name === action.branch })),
        worktree: state.worktree ? { ...state.worktree, branch: action.branch } : state.worktree,
      };

    case 'created':
      return {
        ...state,
        pending: null,
        current: action.branch,
        selected: action.branch,
        draft: '',
        status: 'ready',
        failure: null,
        // Exactly one row may carry the head marker, including when the
        // backend has not echoed the new branch back into the list yet.
        branches: [
          { name: action.branch, isCurrent: true, upstream: null },
          ...state.branches
            .filter((b) => b.name !== action.branch)
            .map((b) => ({ ...b, isCurrent: false })),
        ],
        worktree: state.worktree ? { ...state.worktree, branch: action.branch } : state.worktree,
      };

    case 'refused':
      return {
        ...state,
        pending: null,
        status: 'ready',
        failure: failure(action.failure.refusal, action.failure.message, action.failure.detail),
      };

    case 'dismiss':
      return { ...state, failure: null };

    default:
      return state;
  }
}

/** Branches after the filter box, current one pinned to the top. */
export function filterBranches(
  branches: readonly GitBranchInfo[],
  query: string,
  current: string | null,
): GitBranchInfo[] {
  const needle = query.trim().toLowerCase();
  const matches = needle
    ? branches.filter((b) => b.name.toLowerCase().includes(needle))
    : [...branches];
  return matches.sort((a, b) => {
    if (a.name === current) return -1;
    if (b.name === current) return 1;
    return a.name.localeCompare(b.name);
  });
}
