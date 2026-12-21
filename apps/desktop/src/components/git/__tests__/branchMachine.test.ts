/**
 * Branch-list state machine.
 *
 * The load-bearing assertion here is the dirty-worktree refusal: a `switch`
 * against a dirty tree must set a failure and leave `pending` null, because
 * `BranchSwitcher` only fires `gitSwitchBranch` when `pending` becomes
 * 'switch'. "Refused" and "attempted" are therefore structurally distinct - a
 * refusal can never be laundered into a command whose rejection has to be
 * caught after the fact.
 */
import { describe, it, expect } from 'vitest';
import {
  branchReducer,
  describeDirtyWorktree,
  filterBranches,
  INITIAL_BRANCH_STATE,
  type BranchState,
} from '../branchMachine';
import {
  classifyCheckoutError,
  parseBranchLine,
  parseBranchList,
  BRANCH_LIST_UNAVAILABLE,
  type GitBranchInfo,
  type GitWorktree,
} from '../../../lib/api/git';

const BRANCHES: GitBranchInfo[] = [
  { name: 'main', isCurrent: true, upstream: 'origin/main' },
  { name: 'develop', isCurrent: false, upstream: null },
  { name: 'feature/impact-view', isCurrent: false, upstream: 'origin/feature/impact-view' },
];

function worktree(over: Partial<GitWorktree> = {}): GitWorktree {
  return {
    branch: 'main',
    detached: false,
    dirty: false,
    staged: 0,
    modified: 0,
    untracked: 0,
    conflicted: 0,
    changed: 0,
    clean: true,
    ...over,
  };
}

function loaded(over: Partial<BranchState> = {}): BranchState {
  return { ...branchReducer(INITIAL_BRANCH_STATE, { type: 'loaded', branches: BRANCHES }), ...over };
}

// -- Parsing the backend's string payload ------------------------------------

describe('parseBranchLine', () => {
  it('reads the head marker, name, and upstream out of fetch_branches output', () => {
    // git::workspace::fetch_branches (workspace.rs:196) formats
    //   "{head_char} {name}{  upstream}"
    expect(parseBranchLine('* main  origin/main')).toEqual({
      name: 'main',
      isCurrent: true,
      upstream: 'origin/main',
    });
    expect(parseBranchLine('  develop')).toEqual({
      name: 'develop',
      isCurrent: false,
      upstream: null,
    });
    expect(parseBranchLine('  feature/impact-view  origin/feature/impact-view')).toEqual({
      name: 'feature/impact-view',
      isCurrent: false,
      upstream: 'origin/feature/impact-view',
    });
  });

  it('strips the head marker so callers cannot pass "* main" to git checkout', () => {
    // The terminal slice still does that by hand at terminalStore.ts:618.
    expect(parseBranchLine('* main  origin/main')?.name).toBe('main');
  });

  it('rejects the could-not-open sentinel and junk', () => {
    expect(parseBranchLine(BRANCH_LIST_UNAVAILABLE)).toBeNull();
    expect(parseBranchLine('main')).toBeNull();
    expect(parseBranchLine('*main')).toBeNull();
    expect(parseBranchLine('')).toBeNull();
    expect(parseBranchLine(undefined as unknown as string)).toBeNull();
  });
});

describe('parseBranchList', () => {
  it('flags the backend sentinel instead of rendering an empty repository', () => {
    const parsed = parseBranchList([BRANCH_LIST_UNAVAILABLE]);
    expect(parsed.unavailable).toBe(true);
    expect(parsed.branches).toEqual([]);
  });

  it('parses a normal payload', () => {
    const parsed = parseBranchList(['* main  origin/main', '  develop']);
    expect(parsed.unavailable).toBe(false);
    expect(parsed.branches).toHaveLength(2);
  });

  it('tolerates a non-array payload', () => {
    expect(parseBranchList(null as unknown as string[]).branches).toEqual([]);
  });
});

// -- Loading -----------------------------------------------------------------

describe('branchReducer - loading', () => {
  it('takes the current branch from the head marker', () => {
    expect(loaded().current).toBe('main');
  });

  it('drops a selection that is no longer in the list', () => {
    const state = branchReducer(loaded(), { type: 'select', name: 'develop' });
    expect(state.selected).toBe('develop');
    const refreshed = branchReducer(state, { type: 'loaded', branches: BRANCHES });
    expect(refreshed.selected).toBe('develop');
    const gone = branchReducer(refreshed, { type: 'loaded', branches: [BRANCHES[0]] });
    expect(gone.selected).toBeNull();
  });

  it('records a failed read as an error state, not an empty list', () => {
    const state = branchReducer(INITIAL_BRANCH_STATE, { type: 'failed', message: 'git_branches failed' });
    expect(state.status).toBe('error');
    expect(state.failure?.message).toBe('git_branches failed');
    expect(state.branches).toEqual([]);
  });

  it('ignores selection while a load is in flight', () => {
    const loading = branchReducer(loaded(), { type: 'load' });
    expect(loading.status).toBe('loading');
    expect(branchReducer(loading, { type: 'select', name: 'develop' })).toBe(loading);
  });
});

// -- The dirty-worktree refusal ----------------------------------------------

describe('branchReducer - switch refused on a dirty worktree', () => {
  const dirty = worktree({
    dirty: true,
    clean: false,
    modified: 3,
    untracked: 1,
    changed: 4,
  });

  it('refuses without arming the command', () => {
    const state = branchReducer(
      branchReducer(loaded({ worktree: dirty }), { type: 'select', name: 'feature/impact-view' }),
      { type: 'switch' },
    );
    expect(state.failure?.refusal).toBe('dirty');
    // The whole point: nothing was attempted, so there is no rejected promise
    // for the component to swallow.
    expect(state.pending).toBeNull();
    expect(state.selected).toBe('feature/impact-view');
  });

  it('names what is in the way so the fix is obvious', () => {
    const message = describeDirtyWorktree(dirty);
    expect(message).toMatch(/4 uncommitted files/);
    expect(message).toMatch(/3 modified/);
    expect(message).toMatch(/1 untracked/);
  });

  it('uses the singular for a single dirty file', () => {
    const single = worktree({ clean: false, dirty: true, modified: 1, changed: 1 });
    expect(describeDirtyWorktree(single)).toBe(
      'Switching branches is refused: 1 uncommitted file (1 modified). Commit, stash, or discard them first.',
    );
    // The noun follows the file count, not the number of buckets.
    const mixed = worktree({ clean: false, dirty: true, modified: 1, untracked: 1, changed: 2 });
    expect(describeDirtyWorktree(mixed)).toMatch(/2 uncommitted files \(1 modified, 1 untracked\)/);
  });

  it('says nothing when the tree is clean', () => {
    expect(describeDirtyWorktree(worktree())).toBe('');
    expect(describeDirtyWorktree(null)).toBe('');
  });

  it('falls back to the changed count when no individual bucket is set', () => {
    expect(describeDirtyWorktree(worktree({ clean: false, dirty: true, changed: 7 }))).toMatch(
      /7 uncommitted files/,
    );
  });

  it('still switches on a clean worktree', () => {
    const state = branchReducer(
      branchReducer(loaded({ worktree: worktree() }), { type: 'select', name: 'develop' }),
      { type: 'switch' },
    );
    expect(state.failure).toBeNull();
    expect(state.pending).toBe('switch');
  });
});

// -- Other guards ------------------------------------------------------------

describe('branchReducer - switch guards', () => {
  it('refuses with nothing selected', () => {
    const state = branchReducer(loaded(), { type: 'switch' });
    expect(state.failure?.refusal).toBe('no-selection');
    expect(state.pending).toBeNull();
  });

  it('refuses to switch to the branch already checked out', () => {
    const state = branchReducer(branchReducer(loaded(), { type: 'select', name: 'main' }), { type: 'switch' });
    expect(state.failure?.refusal).toBe('same-branch');
    expect(state.failure?.message).toMatch(/Already on main/);
    expect(state.pending).toBeNull();
  });

  it('does not re-arm while a command is already in flight', () => {
    const armed = branchReducer(branchReducer(loaded(), { type: 'select', name: 'develop' }), { type: 'switch' });
    expect(branchReducer(armed, { type: 'create' })).toBe(armed);
  });

  it('moves the marker to the new branch and clears the failure on success', () => {
    const state = branchReducer(loaded(), { type: 'switched', branch: 'develop' });
    expect(state.current).toBe('develop');
    expect(state.selected).toBe('develop');
    expect(state.pending).toBeNull();
    expect(state.branches.filter((b) => b.isCurrent).map((b) => b.name)).toEqual(['develop']);
  });

  it('keeps the worktree snapshot pointed at the new branch', () => {
    const state = branchReducer(loaded({ worktree: worktree() }), { type: 'switched', branch: 'develop' });
    expect(state.worktree?.branch).toBe('develop');
  });

  it('records a server-side refusal as a failure and disarms', () => {
    const armed = branchReducer(branchReducer(loaded(), { type: 'select', name: 'develop' }), { type: 'switch' });
    const refused = branchReducer(armed, {
      type: 'refused',
      failure: classifyCheckoutError(new Error('error: Your local changes to the following files would be overwritten by checkout')),
    });
    expect(refused.pending).toBeNull();
    expect(refused.failure?.refusal).toBe('dirty');
    expect(refused.current).toBe('main');
  });
});

// -- Create ------------------------------------------------------------------

describe('branchReducer - create', () => {
  it('refuses an empty name', () => {
    const state = branchReducer(branchReducer(loaded(), { type: 'draft', value: '   ' }), { type: 'create' });
    expect(state.failure?.refusal).toBe('invalid-name');
    expect(state.pending).toBeNull();
  });

  it('refuses a name with a space', () => {
    const state = branchReducer(branchReducer(loaded(), { type: 'draft', value: 'my branch' }), { type: 'create' });
    expect(state.failure?.refusal).toBe('invalid-name');
    expect(state.failure?.message).toMatch(/cannot contain spaces/);
  });

  it('refuses a duplicate name', () => {
    const state = branchReducer(branchReducer(loaded(), { type: 'draft', value: 'develop' }), { type: 'create' });
    expect(state.failure?.refusal).toBe('invalid-name');
    expect(state.failure?.message).toMatch(/already exists/);
  });

  it('arms the create, and does not refuse it for a dirty tree', () => {
    // Creating at HEAD rewrites no file, so a dirty worktree is not a hazard
    // here the way it is for a switch. If the backend still refuses, the
    // classifier routes it to the same 'dirty' failure.
    const state = branchReducer(
      branchReducer(loaded({ worktree: worktree({ clean: false, dirty: true, modified: 2, changed: 2 }) }), {
        type: 'draft',
        value: 'feature/impact-view-2',
      }),
      { type: 'create' },
    );
    expect(state.pending).toBe('create');
    expect(state.failure).toBeNull();
  });

  it('adds the new branch at the head of the list and clears the draft', () => {
    const armed = branchReducer(branchReducer(loaded(), { type: 'draft', value: 'feature/new' }), { type: 'create' });
    const state = branchReducer(armed, { type: 'created', branch: 'feature/new' });
    expect(state.branches[0]).toEqual({ name: 'feature/new', isCurrent: true, upstream: null });
    expect(state.branches.filter((b) => b.isCurrent)).toHaveLength(1);
    expect(state.draft).toBe('');
    expect(state.pending).toBeNull();
  });
});

// -- Errors never disappear silently -----------------------------------------

describe('branchReducer - error visibility', () => {
  it('clears a failure when the selection changes, so a stale refusal is not misread', () => {
    const refused = branchReducer(branchReducer(loaded(), { type: 'select', name: 'main' }), { type: 'switch' });
    expect(refused.failure).not.toBeNull();
    expect(branchReducer(refused, { type: 'select', name: 'develop' }).failure).toBeNull();
  });

  it('dismisses on demand', () => {
    const failed = branchReducer(INITIAL_BRANCH_STATE, { type: 'failed', message: 'boom' });
    expect(branchReducer(failed, { type: 'dismiss' }).failure).toBeNull();
  });
});

describe('classifyCheckoutError', () => {
  const cases: Array<[string, string]> = [
    ['error: Your local changes to the following files would be overwritten by checkout', 'dirty'],
    ['error: Your local changes would be overwritten by merge', 'dirty'],
    ['error: cannot lock ref \'refs/heads/x\': is at 1 but expected 2', 'locked'],
    ["error: Unable to create 'C:/repo/.git/index.lock': File exists", 'locked'],
    ['error: the requested upstream branch does not exist', 'missing'],
    ['error: reference is not a tree', 'missing'],
    ['error: cannot switch branch while merging', 'in-progress'],
    ['Git workspace requires Pro', 'pro'],
  ];

  it.each(cases)('maps %s to %s', (message, refusal) => {
    expect(classifyCheckoutError(new Error(message)).refusal).toBe(refusal);
  });

  it('keeps the raw backend text as detail while showing a plain sentence', () => {
    const failure = classifyCheckoutError(new Error("error: Unable to create 'C:/repo/.git/index.lock'"));
    expect(failure.message).toMatch(/locked by another git process/);
    expect(failure.detail).toBe("error: Unable to create 'C:/repo/.git/index.lock'");
  });

  it('never invents a message for an unrecognised failure', () => {
    const failure = classifyCheckoutError(new Error('something else entirely'));
    expect(failure.refusal).toBe('unknown');
    expect(failure.message.length).toBeGreaterThan(0);
    expect(failure.detail).toBe('something else entirely');
  });
});

// -- Filtering ---------------------------------------------------------------

describe('filterBranches', () => {
  it('pins the current branch to the top and sorts the rest by name', () => {
    expect(filterBranches(BRANCHES, '', 'main').map((b) => b.name)).toEqual([
      'main',
      'develop',
      'feature/impact-view',
    ]);
    expect(filterBranches(BRANCHES, '', 'feature/impact-view').map((b) => b.name)).toEqual([
      'feature/impact-view',
      'develop',
      'main',
    ]);
  });

  it('matches case-insensitively on a substring', () => {
    expect(filterBranches(BRANCHES, 'IMPACT', 'main').map((b) => b.name)).toEqual(['feature/impact-view']);
    expect(filterBranches(BRANCHES, 'zzz', 'main')).toEqual([]);
  });
});
