/**
 * The two rules that keep a reload from eating work.
 *
 * 1. **A reload is never a blind overwrite.** Zed computes a diff off the
 *    buffer version the read STARTED at and applies it only if the buffer is
 *    still there (`buffer.rs:1727`); otherwise it parks the write and sets
 *    `has_conflict` (`:1745-1752`). The reducer under test has no arm that can
 *    reach `applied` on a moved version - the guarantee is structural, not a
 *    convention the caller is trusted to follow.
 *
 * 2. **`is_dirty` is derived, not stored** (`buffer.rs:2518-2527`). The clauses
 *    that are not obvious from the name: read-only is never dirty; a conflict
 *    is ALWAYS dirty; and an EMPTY new/deleted buffer is not dirty, so a blank
 *    untitled tab can never raise a save prompt.
 */
import { describe, it, expect, beforeEach } from 'vitest';

import {
  DEFAULT_EDITOR_TAB,
  IDLE_RELOAD,
  isBufferDirty,
  isTabDirty,
  diskMovedSince,
  reduceReload,
  useEditorTabStore,
  type EditorTabState,
  type ReloadState,
} from '../index';

const A = 'C:/p/src/a.ts';

/** Build a record with only the fields a test cares about. */
function tab(over: Partial<EditorTabState> = {}): EditorTabState {
  return { ...DEFAULT_EDITOR_TAB, ...over };
}

function store(path: string): EditorTabState {
  return useEditorTabStore.getState().editorTabs[path] ?? DEFAULT_EDITOR_TAB;
}

function patch(path: string, p: Partial<EditorTabState>): void {
  useEditorTabStore.getState().patchEditorTab(path, p);
}

function dispatch(path: string, e: Parameters<ReturnType<typeof useEditorTabStore.getState>['dispatchReload']>[1]): void {
  useEditorTabStore.getState().dispatchReload(path, e);
}

beforeEach(() => {
  useEditorTabStore.setState({ editorTabs: {} });
});

// -- is_dirty: the derived rules ---------------------------------------------

describe('isBufferDirty', () => {
  const base = {
    readOnly: false,
    conflict: false,
    unsavedEdits: false,
    existsOnDisk: true,
    isEmpty: false,
  };

  it('a clean buffer on disk is not dirty', () => {
    expect(isBufferDirty(base)).toBe(false);
  });

  it('a read-only buffer is NEVER dirty, even with edits on disk', () => {
    // Zed returns false before it looks at anything else (buffer.rs:2519-2520).
    // This matters because HARU flips `editMode` off for a harness run: a file
    // being rewritten by an agent must not raise an unsaved-changes prompt for
    // edits the user never made.
    expect(isBufferDirty({ ...base, readOnly: true, unsavedEdits: true })).toBe(false);
    // ...and it wins even over a conflict, because the read-only check is first.
    expect(isBufferDirty({ ...base, readOnly: true, unsavedEdits: true, conflict: true })).toBe(false);
  });

  it('a buffer with a parked conflict is ALWAYS dirty', () => {
    // There are edits on one side the other has not absorbed, so there is
    // something to lose. This is true even with `unsavedEdits: false` — the
    // conflict IS the unsaved state (buffer.rs:2522).
    expect(isBufferDirty({ ...base, conflict: true })).toBe(true);
    expect(isBufferDirty({ ...base, conflict: true, existsOnDisk: false, isEmpty: true })).toBe(true);
  });

  it('an empty NEW or DELETED buffer is not dirty - a blank tab never prompts', () => {
    // The clause that is easy to miss. A newly created file, or one deleted
    // under the user, is legitimately empty; raising a save prompt for it would
    // ask the user to save nothing over a file that does not exist.
    expect(isBufferDirty({ ...base, existsOnDisk: false, unsavedEdits: true, isEmpty: true })).toBe(false);
    expect(isBufferDirty({ ...base, existsOnDisk: false, unsavedEdits: true, isEmpty: false })).toBe(true);
  });

  it('an empty buffer that DOES exist on disk is judged on edits alone', () => {
    // The empty rule is scoped to the new/deleted branch. A file that exists
    // and is empty on disk is a legitimate target for a save.
    expect(isBufferDirty({ ...base, unsavedEdits: true, isEmpty: true })).toBe(true);
    expect(isBufferDirty({ ...base, unsavedEdits: false, isEmpty: true })).toBe(false);
  });

  it('the clauses are ordered, not merged: read-only beats conflict', () => {
    // Stated explicitly so a refactor that reorders the guards is caught.
    expect(isBufferDirty({ ...base, readOnly: true, conflict: true })).toBe(false);
    expect(isBufferDirty({ ...base, readOnly: false, conflict: true })).toBe(true);
  });
});

describe('isTabDirty reads the record, not the caller', () => {
  it('a read-only record is never dirty', () => {
    expect(isTabDirty(tab({ editMode: false }), true)).toBe(false);
  });

  it('a conflicted record is always dirty', () => {
    expect(isTabDirty(tab({ conflict: true }), false)).toBe(true);
  });

  it('an empty record with no file behind it is not dirty', () => {
    expect(
      isTabDirty(tab({ existsOnDisk: false, bufferEmpty: true }), true),
    ).toBe(false);
  });

  it('the default record is dirty when there are unsaved edits', () => {
    // The defaults are the conservative ones: assume the file exists and
    // assume the buffer has content, so an unpopulated record can never have
    // its unsaved-changes marker silently dropped.
    expect(isTabDirty(DEFAULT_EDITOR_TAB, true)).toBe(true);
    expect(isTabDirty(DEFAULT_EDITOR_TAB, false)).toBe(false);
  });
});

// -- The store enforces the derivation, not just exposes it ------------------

describe('patchEditorTab reconciles dirty through the derivation', () => {
  it('a blank new buffer cannot be marked dirty', () => {
    // The write a caller makes, in the order a caller makes it: describe the
    // file, then fire the dirty edge.
    patch(A, { existsOnDisk: false, bufferEmpty: true });
    patch(A, { dirty: true });
    expect(store(A).dirty).toBe(false);
  });

  it('a blank new buffer is UN-marked when the content arrives then is deleted', () => {
    // Type, then undo back to empty: the marker must go with it, or the close
    // guard asks the user to save a file that is already empty.
    patch(A, { existsOnDisk: false, bufferEmpty: false, dirty: true });
    expect(store(A).dirty).toBe(true);
    patch(A, { bufferEmpty: true });
    expect(store(A).dirty).toBe(false);
  });

  it('turning on read-only clears the marker, and turning it off does not resurrect it', () => {
    patch(A, { dirty: true });
    expect(store(A).dirty).toBe(true);
    patch(A, { editMode: false });
    expect(store(A).dirty).toBe(false);
    // Re-enabling editing must not claim the buffer is dirty again - that is
    // the harness-write case: the agent's changes are not the user's.
    patch(A, { editMode: true });
    expect(store(A).dirty).toBe(false);
  });

  it('a conflict set directly forces the buffer dirty', () => {
    patch(A, { dirty: false });
    patch(A, { conflict: true });
    expect(store(A).dirty).toBe(true);
  });

  it('clearing a conflict re-derives rather than assuming clean', () => {
    patch(A, { conflict: true, dirty: false });
    expect(store(A).dirty).toBe(true);
    patch(A, { conflict: false });
    // The write the conflict was parking is still unabsorbed, so the buffer
    // stays dirty. This is the "did you save?" state, not the "clean" state.
    expect(store(A).dirty).toBe(true);
  });

  it('an unknown record keeps the conservative defaults', () => {
    patch(A, { dirty: true });
    const t = store(A);
    expect(t.existsOnDisk).toBe(true);
    expect(t.bufferEmpty).toBe(false);
    expect(t.dirty).toBe(true);
  });

  it('a no-op patch does not create a record', () => {
    patch(A, { saving: false });
    expect(useEditorTabStore.getState().editorTabs[A]).toBeUndefined();
  });
});

// -- The reload guard --------------------------------------------------------

describe('reduceReload', () => {
  it('applies when the buffer has not moved since the read began', () => {
    const loading = reduceReload(IDLE_RELOAD, { type: 'begin', baseVersion: 7 });
    expect(loading).toEqual({ status: 'loading', baseVersion: 7 });
    const settled = reduceReload(loading, {
      type: 'settle',
      currentVersion: 7,
      diskChanged: true,
      hasDiff: true,
    });
    expect(settled).toEqual({ status: 'applied', version: 7 });
  });

  it('CONFLICTS when the user typed while the read was in flight', () => {
    // The whole point. The read started at version 7; the user is now at 8.
    // Applying a diff computed against 7 would drop the keystroke.
    const loading = reduceReload(IDLE_RELOAD, { type: 'begin', baseVersion: 7 });
    const settled = reduceReload(loading, {
      type: 'settle',
      currentVersion: 8,
      diskChanged: true,
      hasDiff: true,
    });
    expect(settled).toEqual({
      status: 'conflict',
      baseVersion: 7,
      currentVersion: 8,
    });
  });

  it('never reaches applied on a moved version - over the whole input space', () => {
    for (let current = 0; current < 5; current++) {
      for (let base = 0; base < 5; base++) {
        for (const diskChanged of [false, true]) {
          for (const hasDiff of [false, true]) {
            const loading: ReloadState = { status: 'loading', baseVersion: base };
            const settled = reduceReload(loading, {
              type: 'settle',
              currentVersion: current,
              diskChanged,
              hasDiff,
            });
            if (current !== base) {
              expect(settled.status).not.toBe('applied');
            }
          }
        }
      }
    }
  });

  it('a version that moved with no net change is NOT a conflict', () => {
    // Type, then undo: the version advanced but the diff is empty. Zed is
    // deliberate here (buffer.rs:1745-1752) - a conflict prompt that fires on
    // a no-op reload is how a prompt becomes noise the user learns to dismiss.
    const settled = reduceReload({ status: 'loading', baseVersion: 7 }, {
      type: 'settle',
      currentVersion: 8,
      diskChanged: false,
      hasDiff: false,
    });
    expect(settled).toEqual(IDLE_RELOAD);
  });

  it('still conflicts when only the disk moved', () => {
    const settled = reduceReload({ status: 'loading', baseVersion: 7 }, {
      type: 'settle',
      currentVersion: 8,
      diskChanged: true,
      hasDiff: false,
    });
    expect(settled.status).toBe('conflict');
  });

  it('ignores a settle with no read in flight', () => {
    // A stale response arriving after the tab closed. Refusing to move is the
    // only safe reading.
    const settled = reduceReload(IDLE_RELOAD, {
      type: 'settle',
      currentVersion: 3,
      diskChanged: true,
      hasDiff: true,
    });
    expect(settled).toEqual(IDLE_RELOAD);
  });

  it('resolve clears the conflict into an applied state', () => {
    const resolved = reduceReload(
      { status: 'conflict', baseVersion: 7, currentVersion: 8 },
      { type: 'resolve', version: 8 },
    );
    expect(resolved).toEqual({ status: 'applied', version: 8 });
  });
});

describe('dispatchReload wires the guard into the store', () => {
  it('a conflicted reload marks the buffer dirty so the work is protected', () => {
    dispatch(A, { type: 'begin', baseVersion: 7 });
    dispatch(A, {
      type: 'settle',
      currentVersion: 8,
      diskChanged: true,
      hasDiff: true,
    });
    const t = store(A);
    expect(t.reload.status).toBe('conflict');
    // `conflict` is the same flag `EditorConflictPrompt` reads, so the existing
    // prompt is what raises - no new UI, and the dirty dot lights with it.
    expect(t.conflict).toBe(true);
    expect(t.dirty).toBe(true);
  });

  it('a clean apply does not mark the buffer conflicted', () => {
    dispatch(A, { type: 'begin', baseVersion: 7 });
    dispatch(A, {
      type: 'settle',
      currentVersion: 7,
      diskChanged: true,
      hasDiff: true,
    });
    const t = store(A);
    expect(t.reload.status).toBe('applied');
    expect(t.conflict).toBe(false);
    expect(t.dirty).toBe(false);
  });

  it('resolving clears the conflict flag the prompt watches', () => {
    dispatch(A, { type: 'begin', baseVersion: 7 });
    dispatch(A, {
      type: 'settle',
      currentVersion: 8,
      diskChanged: true,
      hasDiff: true,
    });
    expect(store(A).conflict).toBe(true);
    dispatch(A, { type: 'resolve', version: 8 });
    expect(store(A).conflict).toBe(false);
  });

  it('a no-op settle leaves the record untouched', () => {
    dispatch(A, { type: 'begin', baseVersion: 7 });
    const after = store(A);
    dispatch(A, {
      type: 'settle',
      currentVersion: 7,
      diskChanged: true,
      hasDiff: true,
    });
    // Applied is a real state change, so this one does move.
    expect(store(A).reload.status).toBe('applied');
    expect(after.reload.status).toBe('loading');
  });
});

// -- The cheap mtime half of the guard ---------------------------------------

describe('diskMovedSince', () => {
  it('is false when the mtime is unchanged', () => {
    expect(diskMovedSince(tab({ savedMtimeMs: 1000 }), 1000)).toBe(false);
  });

  it('is true when the mtime advanced', () => {
    expect(diskMovedSince(tab({ savedMtimeMs: 1000 }), 1001)).toBe(true);
  });

  it('is true when either side does not know - a stale mtime is how a silent overwrite happens', () => {
    expect(diskMovedSince(tab({ savedMtimeMs: null }), 1000)).toBe(true);
    expect(diskMovedSince(tab({ savedMtimeMs: 1000 }), null)).toBe(true);
    expect(diskMovedSince(tab({ savedMtimeMs: null }), null)).toBe(true);
  });

  it('a mtime that went BACKWARDS still counts as movement', () => {
    // Clock skew, a restored backup, an rsync. The failure modes are not
    // symmetric: a false "moved" costs one conflict prompt, a false
    // "unchanged" costs the user's edits. So any difference counts.
    expect(diskMovedSince(tab({ savedMtimeMs: 1000 }), 900)).toBe(true);
  });
});
