import { beforeEach, describe, expect, it, vi } from 'vitest';
import { useHaruStore } from '../../store/haruStore';
import { useThreadSelection } from '../../lib/agent/thread/threadSelection';
import {
  clearThreadSelectionForProject,
  findConversationThread,
  publishThreadSelection,
  restoreAdeThreadFromCanonical,
  selectedThreadForProject,
  selectionDirsForThread,
  type ConversationSelectionSource,
} from '../threadSelectionBridge';

const BASE = 'C:/work/haru';
const WORKTREE = 'C:/work/haru-wt';

function source(overrides: Partial<ConversationSelectionSource> = {}): ConversationSelectionSource {
  return {
    sessions: [],
    pending: [],
    ...overrides,
  };
}

function session(threadId: string, dir: string) {
  return {
    session_id: `s-${threadId}`,
    thread_id: threadId,
    dir,
    started_at_ms: 1,
    status: 'done',
  } as ConversationSelectionSource['sessions'][number];
}

beforeEach(() => {
  useThreadSelection.setState({ byProject: {} });
  useHaruStore.setState({
    projects: [
      {
        id: 'p1',
        name: 'haru',
        path: BASE,
        added_at: 1,
        last_opened_at: 1,
        trusted: true,
      },
    ],
    currentProject: {
      id: 'p1',
      name: 'haru',
      path: WORKTREE,
      added_at: 1,
      last_opened_at: 1,
      trusted: true,
      policyRoot: BASE,
    },
  });
});

describe('thread selection bridge', () => {
  it('publishes under the actual checkout and the base project', () => {
    const state = source({ sessions: [session('t1', WORKTREE)] });
    const dirs = selectionDirsForThread(state, 't1');
    expect(dirs).toEqual(expect.arrayContaining([WORKTREE, BASE]));

    publishThreadSelection(state, 't1');
    expect(selectedThreadForProject([WORKTREE])?.threadId).toBe('t1');
    expect(selectedThreadForProject([BASE])?.threadId).toBe('t1');
  });

  it('clears only the selected project keys when a new thread starts', () => {
    const state = source({ sessions: [session('t1', WORKTREE)] });
    publishThreadSelection(state, 't1');
    clearThreadSelectionForProject(WORKTREE);

    expect(selectedThreadForProject([WORKTREE])).toBeNull();
    expect(selectedThreadForProject([BASE])).toBeNull();
  });

  it('accepts an exact or normalized project key without consulting another project', () => {
    useThreadSelection.getState().selectThread('c:\\WORK\\haru\\', 't1');
    expect(selectedThreadForProject([BASE])?.threadId).toBe('t1');
    expect(selectedThreadForProject(['C:/work/other'])).toBeNull();
  });

  it('validates the thread against the project scope', () => {
    const state = source({ sessions: [session('t1', BASE)] });
    expect(findConversationThread(state, 't1', [BASE])).toEqual({ dir: BASE });
    expect(findConversationThread(state, 't1', ['C:/work/other'])).toBeNull();
  });

  it('restores a validated ADE thread before the surface is revealed', async () => {
    const state = source({ sessions: [session('t1', BASE)] });
    publishThreadSelection(state, 't1');
    const openThread = vi.fn();
    const refresh = vi.fn().mockResolvedValue(undefined);

    const restored = await restoreAdeThreadFromCanonical({
      currentProject: { path: BASE },
      getSource: () => state,
      refresh,
      openThread,
    });

    expect(restored).toBe('t1');
    expect(openThread).toHaveBeenCalledWith('t1', BASE);
    expect(refresh).not.toHaveBeenCalled();
  });

  it('refreshes once before discarding an unknown thread', async () => {
    useThreadSelection.getState().selectThread(BASE, 'missing');
    const openThread = vi.fn();
    const refresh = vi.fn().mockResolvedValue(undefined);

    const restored = await restoreAdeThreadFromCanonical({
      currentProject: { path: BASE },
      getSource: () => source(),
      refresh,
      openThread,
    });

    expect(restored).toBeNull();
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(openThread).not.toHaveBeenCalled();
    expect(useThreadSelection.getState().byProject[BASE]).toBeUndefined();
  });
});
