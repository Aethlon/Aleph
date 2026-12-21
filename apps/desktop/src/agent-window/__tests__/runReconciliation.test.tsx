import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  harnessListQueue,
  harnessListSessions,
  type HarnessQueuedTask,
  type HarnessSession,
} from '../../lib/api/harness';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import { useAgentWindowStore } from '../agentStore';
import { useAgentRunStore } from '../../store/agentRunStore';
import {
  groupConversations,
  reconcileRunState,
  refreshConversations,
} from '../conversations/useConversations';
import { useRunReconciliation } from '../conversations/runReconciliation';

vi.mock('../../lib/api/harness', () => ({
  harnessListSessions: vi.fn(),
  harnessListQueue: vi.fn(),
}));

const DIR = 'C:/work/reconcile';

const session = (
  over: Partial<HarnessSession> & Pick<HarnessSession, 'session_id'>,
): HarnessSession => ({
  dir: DIR,
  thread_id: 't1',
  status: 'running',
  mode: 'agent',
  prompt: 'first prompt',
  turns_used: 3,
  started_at_ms: 1_000,
  current_stage: 'tools',
  ...over,
});

const queued = (over: Partial<HarnessQueuedTask> = {}): HarnessQueuedTask => ({
  id: 'queued-1',
  dir: DIR,
  thread_id: 't1',
  prompt: 'then run the tests',
  queued_at_ms: 2_000,
  ...over,
});

beforeEach(async () => {
  localStorage.clear();
  vi.clearAllMocks();
  globalEventBus.clear();
  useAgentWindowStore.setState({
    sessions: [],
    pending: [],
    sessionsLoading: false,
    view: 'home',
    openConversationId: null,
    navStack: [{ view: 'home', conversationId: null }],
    navIndex: 0,
  });
  useAgentRunStore.setState({ runs: [], dags: [], approvals: [], ready: true });
  vi.mocked(harnessListSessions).mockResolvedValue([]);
  vi.mocked(harnessListQueue).mockResolvedValue([]);
  await refreshConversations();
});

describe('run reconciliation', () => {
  it('clears a stale running session whose finish event was dropped', async () => {
    const stale = session({ session_id: 's1', status: 'running' });
    const terminal = { ...stale, status: 'interrupted', ended_at_ms: 5_000 };
    useAgentWindowStore.setState({
      sessions: [stale],
      pending: [{
        sessionId: 's1',
        threadId: 't1',
        dir: DIR,
        prompt: 'already sent',
        ts: Date.now() - 1_000,
      }],
    });
    vi.mocked(harnessListSessions).mockResolvedValue([terminal]);
    vi.mocked(harnessListQueue).mockResolvedValue([]);

    const { result } = renderHook(() =>
      useRunReconciliation({ active: true, threadId: 't1' }),
    );

    await waitFor(() => expect(result.current.phase).toBe('stale'));

    const state = useAgentWindowStore.getState();
    expect(state.sessions[0]).toMatchObject({ session_id: 's1', status: 'interrupted' });
    // The optimistic row existed before the authoritative read, so it is proven
    // stale immediately rather than keeping the composer in Steer mode.
    expect(state.pending).toHaveLength(0);

    const groups = groupConversations(state.sessions, state.pending, [], []);
    expect(groups[0].items[0]).toMatchObject({ status: 'interrupted', running: false });
  });

  it('surfaces a real queued follow-up without marking the thread live or auto-starting it', async () => {
    const done = session({ session_id: 's1', status: 'completed', ended_at_ms: 4_000 });
    useAgentWindowStore.setState({ sessions: [done], pending: [] });
    vi.mocked(harnessListSessions).mockResolvedValue([done]);
    vi.mocked(harnessListQueue).mockResolvedValue([queued()]);

    const { result } = renderHook(() =>
      useRunReconciliation({ active: true, threadId: 't1' }),
    );

    await waitFor(() => expect(result.current.phase).toBe('queued'));

    const state = useAgentWindowStore.getState();
    expect(state.pending).toEqual([
      expect.objectContaining({ sessionId: 'queued-1', threadId: 't1', prompt: 'then run the tests' }),
    ]);
    const groups = groupConversations(state.sessions, state.pending, [], []);
    expect(groups[0].items[0]).toMatchObject({
      status: 'completed',
      running: false,
      queuedCount: 1,
    });
  });

  it('keeps a pending row created while the authoritative read was in flight, then clears it on the next check', async () => {
    let release!: (rows: HarnessSession[]) => void;
    const stale = session({ session_id: 's1', status: 'running' });
    const terminal = { ...stale, status: 'completed', ended_at_ms: 5_000 };
    useAgentWindowStore.setState({ sessions: [stale], pending: [] });
    vi.mocked(harnessListSessions)
      .mockReturnValueOnce(new Promise<HarnessSession[]>((resolve) => { release = resolve; }))
      .mockResolvedValue([terminal]);
    vi.mocked(harnessListQueue).mockResolvedValue([]);

    const { result } = renderHook(() =>
      useRunReconciliation({ active: true, threadId: 't1' }),
    );

    // This row is created after the first read started; a slow start must not
    // be erased by that read.
    useAgentWindowStore.getState().addPending({
      sessionId: 's2',
      threadId: 't1',
      dir: DIR,
      prompt: 'just sent',
      ts: Date.now(),
    });
    release([terminal]);

    await waitFor(() => expect(result.current.phase).toBe('stale'));
    // The retry proves the terminal state and drops the optimistic row.
    await waitFor(
      () => expect(useAgentWindowStore.getState().pending).toHaveLength(0),
      { timeout: 5_000 },
    );
    expect(useAgentWindowStore.getState().sessions[0].status).toBe('completed');
  });

  it('treats a durable loaded run as history, not a live parent session', () => {
    const done = session({ session_id: 's1', status: 'completed' });
    const groups = groupConversations(
      [done],
      [],
      [],
      [{
        id: 'run-1',
        dir: DIR,
        projectName: 'test',
        goal: 'stale worker',
        kind: 'research',
        status: 'running',
        turnsUsed: 1,
        timeMs: 1000,
        parentSessionId: 's1',
        startedAt: 1_000,
        source: 'load',
      }],
    );
    expect(groups[0].items[0].running).toBe(false);
  });

  it('reads the authoritative list directly', async () => {
    vi.mocked(harnessListSessions).mockResolvedValue([
      session({ session_id: 's1', status: 'failed', ended_at_ms: 3_000 }),
    ]);
    vi.mocked(harnessListQueue).mockResolvedValue([]);

    const snapshot = await reconcileRunState();
    expect(snapshot.liveThreadIds.size).toBe(0);
    expect(snapshot.sessions[0].status).toBe('failed');
  });

  it('re-checks when a run event arrives, without waiting for a timer', async () => {
    const live = session({ session_id: 's1', status: 'running' });
    useAgentWindowStore.setState({ sessions: [live], pending: [] });
    vi.mocked(harnessListSessions).mockResolvedValue([live]);
    vi.mocked(harnessListQueue).mockResolvedValue([]);

    const { result } = renderHook(() =>
      useRunReconciliation({ active: true, threadId: 't1' }),
    );
    await waitFor(() => expect(result.current.phase).toBe('live'));

    // The finish is delivered on the bus (live now, replayed after reconnect).
    vi.mocked(harnessListSessions).mockResolvedValue([
      { ...live, status: 'completed', ended_at_ms: 5_000 },
    ]);
    act(() => {
      globalEventBus.emit('session.finish', { session_id: 's1' });
    });

    await waitFor(() => expect(result.current.phase).toBe('stale'), { timeout: 5_000 });
  });

  it('does not re-check on a fixed interval while the run stays live', async () => {
    vi.useFakeTimers();
    try {
      const live = session({ session_id: 's1', status: 'running' });
      useAgentWindowStore.setState({ sessions: [live], pending: [] });
      vi.mocked(harnessListSessions).mockResolvedValue([live]);
      vi.mocked(harnessListQueue).mockResolvedValue([]);

      const { result } = renderHook(() =>
        useRunReconciliation({ active: true, threadId: 't1' }),
      );
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(result.current.phase).toBe('live');
      const reads = vi.mocked(harnessListSessions).mock.calls.length;

      // A quiet minute: no event, no wake, so no read. A 15s poll would read
      // four times here.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(60_000);
      });
      expect(vi.mocked(harnessListSessions).mock.calls.length).toBe(reads);
    } finally {
      vi.useRealTimers();
    }
  });

  it('re-checks on focus as the bounded fallback after a missed event', async () => {
    const live = session({ session_id: 's1', status: 'running' });
    useAgentWindowStore.setState({ sessions: [live], pending: [] });
    vi.mocked(harnessListSessions).mockResolvedValue([live]);
    vi.mocked(harnessListQueue).mockResolvedValue([]);

    const { result } = renderHook(() =>
      useRunReconciliation({ active: true, threadId: 't1' }),
    );
    await waitFor(() => expect(result.current.phase).toBe('live'));

    vi.mocked(harnessListSessions).mockResolvedValue([
      { ...live, status: 'interrupted', ended_at_ms: 5_000 },
    ]);
    act(() => {
      window.dispatchEvent(new Event('focus'));
    });

    await waitFor(() => expect(result.current.phase).toBe('stale'), { timeout: 5_000 });
  });
});
