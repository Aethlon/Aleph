import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, renderHook } from '@testing-library/react';
import { groupConversations, readSessionCache, refreshConversations, restoreConversationCache, useConversations } from '../conversations/useConversations';
import { CLOSED_THREAD_CAP, SESSION_ROW_TEXT_CAP, useAgentWindowStore } from '../agentStore';
import { readThreadCache, writeThreadCache } from '../canvas/threadCache';
import { useAgentPrefs } from '../prefs';
import { harnessListQueue, harnessListSessions, type HarnessSession } from '../../lib/api/harness';
import { globalEventBus } from '../../lib/agent/stream/event-bus';

vi.mock('../../lib/api/harness', () => ({
  harnessListQueue: vi.fn(),
  harnessListSessions: vi.fn(),
}));

function session(over: Partial<HarnessSession> & Pick<HarnessSession, 'session_id'>): HarnessSession {
  return {
    dir: 'C:/work/haru',
    status: 'completed',
    mode: 'agent',
    prompt: 'first prompt',
    turns_used: 1,
    started_at_ms: 1_000,
    current_stage: 'done',
    ...over,
  };
}

describe('agent-window thread model', () => {
  beforeEach(() => {
    useAgentWindowStore.setState({
      sessions: [],
      pending: [],
      sessionsLoading: true,
      view: 'home',
      openConversationId: null,
      closedThreadIds: [],
      navStack: [{ view: 'home', conversationId: null }],
      navIndex: 0,
    });
    useAgentPrefs.setState({ lastThreadId: null });
  });

  it('groups follow-up sessions into one conversation, keyed by thread id', () => {
    const groups = groupConversations(
      [
        session({ session_id: 's1', thread_id: 't1', prompt: 'Fix the parser', started_at_ms: 100 }),
        session({
          session_id: 's2',
          thread_id: 't1',
          prompt: 'Now add a test',
          status: 'running',
          started_at_ms: 200,
        }),
      ],
      [],
      [],
    );

    expect(groups).toHaveLength(1);
    const item = groups[0].items[0];
    expect(item.threadId).toBe('t1');
    expect(item.sessionId).toBe('s2');
    expect(item.sessionIds).toEqual(['s1', 's2']);
    // The first prompt names the thread; follow-ups are turns, not new chats.
    expect(item.title).toBe('Fix the parser');
    expect(item.running).toBe(true);
  });

  it('carries the thread worktree through grouping', () => {
    const groups = groupConversations(
      [
        session({
          session_id: 's1',
          thread_id: 't1',
          worktree: 'C:/data/worktrees/haru-abc',
          worktree_branch: 'haru/abc',
        }),
      ],
      [],
      [],
    );
    expect(groups[0].items[0].worktree).toBe('C:/data/worktrees/haru-abc');
    expect(groups[0].items[0].worktreeBranch).toBe('haru/abc');
  });

  it('carries the remote-tool target through follow-ups and optimistic rows', () => {
    const groups = groupConversations(
      [
        session({ session_id: 's1', thread_id: 't1', remote_server_id: 'srv-1' }),
        session({ session_id: 's2', thread_id: 't1', started_at_ms: 200 }),
      ],
      [
        {
          sessionId: 'queued-1',
          threadId: 't1',
          dir: 'C:/work/haru',
          remoteServerId: 'srv-1',
          prompt: 'queued follow-up',
          ts: 3_000,
        },
      ],
      [],
    );
    expect(groups[0].items[0].remoteServerId).toBe('srv-1');

    const [pending] = groupConversations([], [{
      sessionId: 'pending-1',
      threadId: 't2',
      dir: 'C:/work/haru',
      remoteServerId: 'srv-2',
      prompt: 'new remote task',
      ts: 4_000,
    }], []);
    expect(pending.items[0].remoteServerId).toBe('srv-2');
  });

  it('keeps legacy sessions without a thread id as separate conversations', () => {
    const groups = groupConversations(
      [
        session({ session_id: 'legacy-a', started_at_ms: 10 }),
        session({ session_id: 'legacy-b', started_at_ms: 20 }),
      ],
      [],
      [],
    );
    expect(groups[0].items.map((i) => i.threadId).sort()).toEqual(['legacy-a', 'legacy-b']);
  });

  it('does not let an optimistic pending row replace a live thread', () => {
    const groups = groupConversations(
      [session({ session_id: 's1', thread_id: 't1' })],
      [
        {
          sessionId: 'queued-123',
          threadId: 't1',
          dir: 'C:/work/haru',
          prompt: 'queued follow-up',
          ts: 2_000,
        },
      ],
      [],
    );
    expect(groups[0].items).toHaveLength(1);
    expect(groups[0].items[0].sessionId).toBe('s1');
    expect(groups[0].items[0].queuedCount).toBe(1);
  });

  it('shows a new prompt before its checkout or session is ready', () => {
    const [project] = groupConversations([], [{
      sessionId: 'pending-t1',
      threadId: 't1',
      dir: 'C:/work/haru',
      prompt: 'Open the component',
      ts: 2_000,
    }], []);
    expect(project.items[0]).toMatchObject({ title: 'Open the component', status: 'starting', pending: true });
  });

  it('observes an accepted follow-up before the session list refreshes', () => {
    const [project] = groupConversations([session({ session_id: 's1', thread_id: 't1' })], [{
      sessionId: 's2',
      threadId: 't1',
      dir: 'C:/work/haru',
      prompt: 'Open the component',
      ts: 2_000,
    }], []);
    expect(project.items[0]).toMatchObject({
      sessionId: 's2',
      sessionIds: ['s1', 's2'],
      running: true,
      pending: false,
    });
  });

  it('remembers the selected thread across a restart', () => {
    useAgentWindowStore.getState().openConversation('thread-42');
    expect(useAgentWindowStore.getState().openConversationId).toBe('thread-42');
    expect(useAgentPrefs.getState().lastThreadId).toBe('thread-42');
  });

  it('publishes sessions before the slow queue and serializes refreshes', async () => {
    type Queue = Awaited<ReturnType<typeof harnessListQueue>>;
    let finishQueue!: (rows: Queue) => void;
    const queue = new Promise<Queue>((resolve) => { finishQueue = resolve; });
    const initial = session({ session_id: 'initial' });
    const latest = session({ session_id: 'latest' });
    vi.mocked(harnessListSessions).mockResolvedValueOnce([initial]).mockResolvedValueOnce([latest]);
    vi.mocked(harnessListQueue).mockReturnValueOnce(queue).mockResolvedValueOnce([]);

    const refresh = refreshConversations();
    await vi.waitFor(() => expect(useAgentWindowStore.getState().sessions).toEqual([initial]));
    expect(useAgentWindowStore.getState().sessionsLoading).toBe(false);
    expect(refreshConversations()).toBe(refresh);
    expect(harnessListSessions).toHaveBeenCalledTimes(1);

    finishQueue([]);
    await refresh;
    expect(useAgentWindowStore.getState().sessions).toEqual([latest]);
    expect(harnessListSessions).toHaveBeenCalledTimes(2);
  });

  it('caps long row text in the session mirror and its cache', async () => {
    localStorage.clear();
    const long = 'x'.repeat(SESSION_ROW_TEXT_CAP + 500);
    vi.mocked(harnessListSessions).mockResolvedValueOnce([
      session({ session_id: 'long', prompt: long, last_summary: long }),
    ]);
    vi.mocked(harnessListQueue).mockResolvedValueOnce([]);

    await refreshConversations();

    const row = useAgentWindowStore.getState().sessions[0];
    expect(row.prompt).toHaveLength(SESSION_ROW_TEXT_CAP);
    expect(row.last_summary).toHaveLength(SESSION_ROW_TEXT_CAP);
    const cached = JSON.parse(localStorage.getItem('haru-agent-sessions-v1') ?? '[]');
    expect(cached[0].prompt).toHaveLength(SESSION_ROW_TEXT_CAP);
  });

  it('bounds closed-thread memory and drops that thread projection', () => {
    writeThreadCache('["C:/p","ct-0"]', { sections: [] });
    writeThreadCache('["C:/p","ct-keep"]', { sections: [] });
    for (let index = 0; index < CLOSED_THREAD_CAP + 3; index += 1) {
      useAgentWindowStore.getState().closeThread(`ct-${index}`);
    }
    const ids = useAgentWindowStore.getState().closedThreadIds;
    expect(ids).toHaveLength(CLOSED_THREAD_CAP);
    expect(ids).not.toContain('ct-0');
    expect(ids).toContain(`ct-${CLOSED_THREAD_CAP + 2}`);
    expect(readThreadCache('["C:/p","ct-0"]')).toBeUndefined();
    expect(readThreadCache('["C:/p","ct-keep"]')).toBeTruthy();
  });
});

describe('cached session rows', () => {
  const CACHE_KEY = 'haru-agent-sessions-v1';

  beforeEach(() => {
    localStorage.clear();
  });

  it('restores a cached live row as interrupted, preserving its fields', () => {
    const cached = [
      session({ session_id: 'live', thread_id: 't-live', status: 'RUNNING', prompt: 'Still going?' }),
      session({ session_id: 'waiting', status: 'Queued' }),
    ];
    localStorage.setItem(CACHE_KEY, JSON.stringify(cached));

    restoreConversationCache();

    const restored = useAgentWindowStore.getState().sessions;
    expect(restored.map((s) => s.status)).toEqual(['interrupted', 'interrupted']);
    expect(restored[0]).toMatchObject({
      session_id: 'live',
      thread_id: 't-live',
      prompt: 'Still going?',
      started_at_ms: 1_000,
    });
    // The cache is normalized on read, not rewritten on disk.
    expect(JSON.parse(localStorage.getItem(CACHE_KEY) ?? '[]')).toEqual(cached);
  });

  it('leaves completed and failed rows unchanged', () => {
    const cached = [
      session({ session_id: 'done', status: 'completed' }),
      session({ session_id: 'bad', status: 'failed' }),
    ];
    localStorage.setItem(CACHE_KEY, JSON.stringify(cached));

    expect(readSessionCache()).toEqual(cached);
  });

  it('returns [] for a malformed cache', () => {
    localStorage.setItem(CACHE_KEY, '{not json');
    expect(readSessionCache()).toEqual([]);

    localStorage.setItem(CACHE_KEY, JSON.stringify({ sessions: [] }));
    expect(readSessionCache()).toEqual([]);
  });
});

describe('rail freshness', () => {
  beforeEach(() => {
    globalEventBus.clear();
  });

  it('refreshes from a session event and never from a timer', async () => {
    vi.mocked(harnessListSessions).mockResolvedValue([]);
    vi.mocked(harnessListQueue).mockResolvedValue([]);
    vi.useFakeTimers();
    const view = renderHook(() => useConversations());
    try {
      const reads = () => vi.mocked(harnessListSessions).mock.calls.length;
      const before = reads();

      act(() => {
        globalEventBus.emit('session.finish', { session_id: 's1' });
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(200);
      });
      expect(reads()).toBe(before + 1);

      // A quiet minute: the rail has no interval, so nothing reads again.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(60_000);
      });
      expect(reads()).toBe(before + 1);
    } finally {
      view.unmount();
      vi.useRealTimers();
    }
  });

  it('repairs a missed update on focus and on visibility', async () => {
    vi.mocked(harnessListSessions).mockResolvedValue([]);
    vi.mocked(harnessListQueue).mockResolvedValue([]);
    const view = renderHook(() => useConversations());
    try {
      const reads = () => vi.mocked(harnessListSessions).mock.calls.length;
      const before = reads();

      act(() => {
        window.dispatchEvent(new Event('focus'));
      });
      await vi.waitFor(() => expect(reads()).toBe(before + 1));

      act(() => {
        document.dispatchEvent(new Event('visibilitychange'));
      });
      await vi.waitFor(() => expect(reads()).toBe(before + 2));
    } finally {
      view.unmount();
    }
  });
});
