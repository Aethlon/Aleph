import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  harnessAbort,
  harnessCancelQueued,
  harnessHistory,
  harnessListQueue,
  harnessListSessions,
  harnessProjectThread,
  harnessSendSteer,
  harnessStartTask,
  type HarnessSession,
  type HarnessTaskSection,
} from '../../../api/harness';
import { useAgentWindowStore } from '../../../../agent-window/agentStore';
import { useAgentPrefs } from '../../../../agent-window/prefs';
import { refreshConversations } from '../../../../agent-window/conversations/useConversations';
import { useCanonicalThread } from '../useCanonicalThread';
import { useThreadSelection } from '../threadSelection';
import { resetThreadSendGuardsForTests } from '../sendGuard';

vi.mock('../../../api/harness', () => ({
  harnessProjectThread: vi.fn(),
  harnessHistory: vi.fn(),
  harnessStartTask: vi.fn(),
  harnessSendSteer: vi.fn(),
  harnessAbort: vi.fn(),
  harnessCancelQueued: vi.fn(),
  harnessListSessions: vi.fn(),
  harnessListQueue: vi.fn(),
}));

const session = (over: Partial<HarnessSession> & Pick<HarnessSession, 'session_id'>): HarnessSession => ({
  dir: 'C:/work/a',
  status: 'completed',
  mode: 'agent',
  prompt: 'first prompt',
  turns_used: 1,
  started_at_ms: 1_000,
  current_stage: 'done',
  ...over,
});

const section = (over: Partial<HarnessTaskSection> = {}): HarnessTaskSection => ({
  task_seq: 1,
  session_id: 's1',
  thread_id: 't1',
  dir: 'C:/work/a',
  goal: 'first prompt',
  status: 'completed',
  started_at_ms: 1_000,
  ended_at_ms: 2_000,
  turns_used: 1,
  files_changed: [],
  messages: [
    { seq: 1, role: 'user', content: 'first prompt', ts: 1_000 },
    { seq: 2, role: 'assistant', content: 'first answer', ts: 1_500 },
  ],
  ...over,
});

const mock = vi.mocked;

beforeEach(async () => {
  localStorage.clear();
  vi.clearAllMocks();
  mock(harnessListSessions).mockResolvedValue([
    session({ session_id: 's1', thread_id: 't1', dir: 'C:/work/a' }),
  ]);
  mock(harnessListQueue).mockResolvedValue([]);
  mock(harnessProjectThread).mockResolvedValue([section()]);
  mock(harnessHistory).mockResolvedValue([]);
  mock(harnessStartTask).mockResolvedValue('s2');
  mock(harnessSendSteer).mockResolvedValue({ status: 'queued', session_id: 's1', steer_id: 'steer-1' });
  mock(harnessAbort).mockResolvedValue();
  mock(harnessCancelQueued).mockResolvedValue(true);

  useAgentWindowStore.setState({
    sessions: [],
    pending: [],
    sessionsLoading: false,
    view: 'home',
    openConversationId: null,
    navStack: [{ view: 'home', conversationId: null }],
    navIndex: 0,
  });
  useAgentPrefs.setState({ lastThreadId: null, drafts: {} });
  useThreadSelection.setState({ byProject: {}, legacyMigrated: {} });
  resetThreadSendGuardsForTests();
  await refreshConversations();
});

describe('useCanonicalThread', () => {
  it('reads the durable thread and renders its turns', async () => {
    const { result } = renderHook(() => useCanonicalThread('C:/work/a', 't1'));

    await waitFor(() => expect(result.current.messages).toHaveLength(2));
    expect(result.current.threadId).toBe('t1');
    expect(result.current.messages.map((message) => message.role)).toEqual(['user', 'assistant']);
    expect(result.current.messages[1].content).toBe('first answer');
    expect(mock(harnessProjectThread)).toHaveBeenCalledWith('C:/work/a', 't1', 's1');
  });

  it('does not keep the previous project transcript when the project switches', async () => {
    let releaseA: (value: HarnessTaskSection[]) => void = () => {};
    mock(harnessProjectThread).mockImplementation((dir) => {
      if (dir === 'C:/work/a') {
        return new Promise<HarnessTaskSection[]>((resolve) => {
          releaseA = resolve;
        });
      }
      return Promise.resolve([]);
    });
    mock(harnessListSessions).mockResolvedValue([
      session({ session_id: 's1', thread_id: 't1', dir: 'C:/work/a' }),
    ]);

    const { result, rerender } = renderHook(
      ({ dir, threadId }: { dir: string; threadId: string | null }) =>
        useCanonicalThread(dir, threadId),
      { initialProps: { dir: 'C:/work/a', threadId: 't1' as string | null } },
    );

    rerender({ dir: 'C:/work/b', threadId: null });

    // The switch clears immediately; the late reply from project A must not land.
    expect(result.current.projectDir).toBe('C:/work/b');
    expect(result.current.messages).toHaveLength(0);
    await act(async () => {
      releaseA([section()]);
    });
    expect(result.current.messages).toHaveLength(0);
  });

  it('sends a follow-up with the thread id and threads history through', async () => {
    const { result } = renderHook(() => useCanonicalThread('C:/work/a', 't1'));
    await waitFor(() => expect(result.current.messages).toHaveLength(2));

    let receipt: Awaited<ReturnType<typeof result.current.send>> | undefined;
    await act(async () => {
      receipt = await result.current.send('now add a test');
    });

    expect(receipt).toMatchObject({ ok: true, status: 'started', sessionId: 's2' });
    expect(mock(harnessStartTask)).toHaveBeenCalledWith(
      expect.objectContaining({
        dir: 'C:/work/a',
        thread_id: 't1',
        prompt: 'now add a test',
        history: [
          { role: 'user', content: 'first prompt' },
          { role: 'assistant', content: 'first answer' },
        ],
      }),
    );
    expect(useAgentWindowStore.getState().pending.some((entry) => entry.sessionId === 's2')).toBe(true);
  });

  it('steers a running session instead of starting a second one', async () => {
    mock(harnessListSessions).mockResolvedValue([
      session({ session_id: 's1', thread_id: 't1', status: 'running' }),
    ]);
    await refreshConversations();

    const { result } = renderHook(() => useCanonicalThread('C:/work/a', 't1'));
    await waitFor(() => expect(result.current.running).toBe(true));

    let receipt: Awaited<ReturnType<typeof result.current.send>> | undefined;
    await act(async () => {
      receipt = await result.current.send('steer this');
    });

    expect(receipt).toMatchObject({ ok: true, status: 'steered' });
    expect(mock(harnessSendSteer)).toHaveBeenCalledWith('s1', 'steer this');
    expect(mock(harnessStartTask)).not.toHaveBeenCalled();
    expect(result.current.messages.some((message) => message.content === 'steer this')).toBe(true);
  });

  it('reports an unavailable thread instead of sending into it', async () => {
    const { result } = renderHook(() => useCanonicalThread('C:/work/a', 'missing-thread'));
    await waitFor(() => expect(result.current.unavailable).toBe(true));

    let receipt: Awaited<ReturnType<typeof result.current.send>> | undefined;
    await act(async () => {
      receipt = await result.current.send('hello');
    });

    expect(receipt).toMatchObject({ ok: false, status: 'error' });
    expect(mock(harnessStartTask)).not.toHaveBeenCalled();
  });

  it('rejects a duplicate send while the first one is in flight', async () => {
    let release: (value: string) => void = () => {};
    mock(harnessStartTask).mockImplementation(
      () => new Promise<string>((resolve) => { release = resolve; }),
    );
    const { result } = renderHook(() => useCanonicalThread('C:/work/a', 't1'));
    await waitFor(() => expect(result.current.messages).toHaveLength(2));

    let first: ReturnType<typeof result.current.send> | undefined;
    let second: ReturnType<typeof result.current.send> | undefined;
    await act(async () => {
      first = result.current.send('same prompt');
      second = result.current.send('same prompt');
      release('s2');
      await Promise.all([first, second]);
    });

    const [firstResult, secondResult] = await Promise.all([first!, second!]);
    expect(firstResult).toMatchObject({ ok: true, status: 'started' });
    expect(secondResult).toMatchObject({ ok: false, status: 'error' });
    expect(secondResult.error).toMatch(/already being sent/i);
    expect(mock(harnessStartTask)).toHaveBeenCalledTimes(1);
  });

  it('propagates a cleared selection instead of resurrecting the old thread', async () => {
    useThreadSelection.getState().selectThread('C:/work/a', 't1');
    const { result } = renderHook(() => useCanonicalThread('C:/work/a'));
    await waitFor(() => expect(result.current.threadId).toBe('t1'));

    act(() => useThreadSelection.getState().selectThread('C:/work/a', null));

    await waitFor(() => expect(result.current.threadId).toBeNull());
  });

  it('mounts on the new-thread state when the intent was explicitly cleared', async () => {
    useThreadSelection.getState().selectThread('C:/work/a', 't1');
    useThreadSelection.getState().selectThread('C:/work/a', null);

    const { result } = renderHook(() => useCanonicalThread('C:/work/a'));

    await waitFor(() => expect(result.current.threads.length).toBeGreaterThan(0));
    expect(result.current.threadId).toBeNull();
  });

  it('never lets another project supply the follow-up history', async () => {
    mock(harnessListSessions).mockResolvedValue([
      session({ session_id: 'a1', thread_id: 'ta', dir: 'C:/work/a', prompt: 'project A task' }),
      session({ session_id: 'b1', thread_id: 'tb', dir: 'C:/work/b', prompt: 'project B task' }),
    ]);
    mock(harnessProjectThread).mockImplementation(async (dir) =>
      dir === 'C:/work/b'
        ? [section({
            session_id: 'b1',
            thread_id: 'tb',
            dir: 'C:/work/b',
            messages: [
              { seq: 1, role: 'user', content: 'project B task', ts: 1_000 },
              { seq: 2, role: 'assistant', content: 'project B answer', ts: 1_500 },
            ],
          })]
        : [section({
            session_id: 'a1',
            thread_id: 'ta',
            dir: 'C:/work/a',
            messages: [
              { seq: 1, role: 'user', content: 'project A task', ts: 1_000 },
              { seq: 2, role: 'assistant', content: 'project A answer', ts: 1_500 },
            ],
          })],
    );
    // Legacy cache still points at project A's thread.
    useAgentPrefs.setState({ lastThreadId: 'ta' });
    useThreadSelection.getState().selectThread('C:/work/b', 'tb');
    await refreshConversations();

    const { result } = renderHook(() => useCanonicalThread('C:/work/b'));
    await waitFor(() => expect(result.current.threadId).toBe('tb'));

    await act(async () => {
      await result.current.send('continue');
    });

    const call = mock(harnessStartTask).mock.calls[0][0];
    expect(call.dir).toBe('C:/work/b');
    expect(call.thread_id).toBe('tb');
    expect(call.history).toEqual([
      { role: 'user', content: 'project B task' },
      { role: 'assistant', content: 'project B answer' },
    ]);
    expect(JSON.stringify(call.history)).not.toContain('project A');
  });

  it('repairs a missed update when the window regains focus', async () => {
    const { result } = renderHook(() => useCanonicalThread('C:/work/a', 't1'));
    await waitFor(() => expect(result.current.messages).toHaveLength(2));

    mock(harnessProjectThread).mockResolvedValue([
      section(),
      section({
        task_seq: 2,
        session_id: 's2',
        started_at_ms: 3_000,
        messages: [
          { seq: 1, role: 'user', content: 'follow-up', ts: 3_000 },
          { seq: 2, role: 'assistant', content: 'second answer', ts: 3_500 },
        ],
      }),
    ]);
    act(() => {
      window.dispatchEvent(new Event('focus'));
    });

    await waitFor(() =>
      expect(result.current.messages.some((message) => message.content === 'second answer')).toBe(true),
    );
  });
});
