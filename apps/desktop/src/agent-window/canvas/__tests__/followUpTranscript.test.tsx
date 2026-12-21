import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import ConversationView from '../ConversationView';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import type { ConversationItem } from '../../conversations/useConversations';
import type { HarnessSession, HarnessTaskSection, HistoryMessage } from '../../../lib/api/harness';
import type { ReactNode } from 'react';

// react-resizable-panels measures its group with ResizeObserver, which jsdom
// does not provide. The canvas only needs the panel ref to stay empty here.
vi.mock('react-resizable-panels', () => ({
  usePanelRef: () => ({ current: null }),
}));

vi.mock('../../../packages/ui/primitives/resizable', () => ({
  ResizablePanelGroup: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ResizablePanel: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ResizableHandle: () => <div />,
}));

vi.mock('../../../lib/api/markers', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/markers')>();
  return {
    ...actual,
    harnessThreadMarkerList: vi.fn().mockResolvedValue([]),
    harnessThreadMarkerAdd: vi.fn().mockResolvedValue(undefined),
  };
});

const projectThread = vi.fn();
const history = vi.fn();
const listSessions = vi.fn();
const listQueue = vi.fn();

vi.mock('../../../lib/api/harness', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/harness')>();
  return {
    ...actual,
    harnessProjectThread: (...args: unknown[]) => projectThread(...args),
    harnessHistory: (...args: unknown[]) => history(...args),
    // The stuck-run reconciler is active whenever `streaming` is true. Keep it
    // on a live session so these transcript tests never trigger recovery.
    harnessListSessions: (...args: unknown[]) => listSessions(...args),
    harnessListQueue: (...args: unknown[]) => listQueue(...args),
  };
});

vi.mock('../../../lib/api/checkpoints', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/checkpoints')>();
  return { ...actual, harnessCheckpointList: vi.fn().mockResolvedValue([]) };
});

// The header pill reads live job/run stores that are unrelated to this test and
// are not seeded by it.
vi.mock('../../chrome/WorkPill', () => ({ default: () => null }));

// Markdown rendering is owned by the chat-rendering agent; this test only cares
// that answer prose reaches the transcript instead of the collapsed work trace.
vi.mock('../../../components/chat/render-markdown', () => ({
  Markdown: ({ children }: { children: ReactNode }) => {
    const text = String(children ?? '');
    if (text.includes('__BAD_RICH__')) throw new Error('malformed rich block');
    return <div>{children}</div>;
  },
}));

const ANSWER = 'The parser now handles quoted strings.';

/** A finished first turn: interim tool work followed by the accepted answer. */
function firstTurn(): HarnessTaskSection {
  return {
    task_seq: 1,
    session_id: 's1',
    thread_id: 't1',
    goal: 'Fix the parser',
    status: 'completed',
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 4,
    files_changed: [],
    messages: [
      { seq: 1, role: 'user', content: 'Fix the parser', ts: 1_000 },
      {
        seq: 2,
        role: 'assistant',
        content: '',
        ts: 1_100,
        parts: {
          reasoning: 'I should read the parser first.',
          tools: [
            { call_id: 'c1', name: 'read_file', status: 'ok', arguments: { path: 'parser.ts' } },
            { call_id: 'c2', name: 'grep', status: 'ok', arguments: { pattern: 'quote' } },
          ],
        },
      },
      {
        seq: 3,
        role: 'assistant',
        content: ANSWER,
        ts: 1_900,
        parts: {
          reasoning: 'The fix is in the tokenizer.',
          events: [
            { kind: 'reasoning', text: 'The fix is in the tokenizer.', ts: 1_800 },
            { kind: 'message', text: ANSWER, ts: 1_900 },
          ],
        },
      },
    ],
  };
}

const SECOND_ANSWER = 'Added a regression test for quoted strings.';

/**
 * The follow-up run. The accepted answer has landed (that is the moment the
 * earlier turn stops being the thread's final reply), while the run flag is
 * still true — the exact state a follow-up send passes through.
 */
function secondTurn(over: Partial<HarnessTaskSection> = {}): HarnessTaskSection {
  return {
    task_seq: 2,
    session_id: 's2',
    thread_id: 't1',
    goal: 'Add a test',
    status: 'running',
    started_at_ms: 3_000,
    ended_at_ms: null,
    turns_used: 3,
    files_changed: [],
    messages: [
      { seq: 1, role: 'user', content: 'Add a test for that', ts: 3_000 },
      {
        seq: 2,
        role: 'assistant',
        content: '',
        ts: 3_100,
        parts: {
          reasoning: 'I need to find the test file.',
          tools: [{ call_id: 'c3', name: 'read_file', status: 'ok', arguments: { path: 'parser.test.ts' } }],
        },
      },
      {
        seq: 3,
        role: 'assistant',
        content: SECOND_ANSWER,
        ts: 3_900,
        parts: {
          reasoning: 'The test file is the right place.',
          events: [
            { kind: 'reasoning', text: 'The test file is the right place.', ts: 3_800 },
            { kind: 'message', text: SECOND_ANSWER, ts: 3_900 },
          ],
        },
      },
    ],
    ...over,
  };
}

/** The same follow-up before its accepted answer exists (still streaming). */
function secondTurnInterim(): HarnessTaskSection {
  const run = secondTurn();
  return { ...run, messages: run.messages.slice(0, 2) };
}

/** A terminal provider rejection of the image input. The trace-only assistant
 *  turn is the kind that used to disappear into the collapsed "Worked" line. */
function visionFailureTurn(): HarnessTaskSection {
  return {
    task_seq: 2,
    session_id: 's2',
    thread_id: 't1',
    goal: 'Read the screenshot',
    status: 'failed',
    started_at_ms: 3_000,
    ended_at_ms: 3_500,
    turns_used: 2,
    files_changed: [],
    error: 'HTTP 400: image_url is not supported by this model',
    messages: [
      {
        seq: 1,
        role: 'user',
        content: 'What is in this screenshot?',
        ts: 3_000,
        parts: { attachments: [{ path: 'shots/ui.png', media_type: 'image/png' }] },
      },
      {
        seq: 2,
        role: 'assistant',
        content: '',
        ts: 3_100,
        parts: {
          reasoning: 'I need to inspect the image.',
          tools: [{ call_id: 'c4', name: 'read_file', status: 'ok', arguments: { path: 'shots/ui.png' } }],
        },
      },
    ],
  };
}

/** A rich block that throws while rendering. Only that row may degrade. */
function badRichTurn(): HarnessTaskSection {
  return {
    task_seq: 1,
    session_id: 's1',
    thread_id: 't1',
    goal: 'Bad block',
    status: 'completed',
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 1,
    files_changed: [],
    messages: [
      { seq: 1, role: 'user', content: 'Keep this visible', ts: 1_000 },
      { seq: 2, role: 'assistant', content: '__BAD_RICH__', ts: 1_100 },
      { seq: 3, role: 'assistant', content: 'And this after it', ts: 1_900 },
    ],
  };
}

/** Persisted JSON with wrong shapes in every array seam. */
function malformedPartsTurn(): HarnessTaskSection {
  return {
    task_seq: 1,
    session_id: 's1',
    thread_id: 't1',
    goal: 'Malformed parts',
    status: 'completed',
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 1,
    files_changed: [],
    messages: [
      {
        seq: 1,
        role: 'assistant',
        content: 'Still readable',
        ts: 1_100,
        parts: {
          tools: { length: 2, 0: { name: 'read_file' } },
          events: { length: 1, 0: { kind: 'reasoning' } },
          attachments: { length: 1 },
        },
      },
    ],
  } as unknown as HarnessTaskSection;
}

function conversation(over: Partial<ConversationItem> = {}): ConversationItem {
  return {
    sessionId: 's2',
    threadId: 't1',
    sessionIds: ['s1', 's2'],
    dir: 'C:/work/transcript',
    title: 'Fix the parser',
    status: 'running',
    startedAtMs: 1_000,
    running: true,
    ...over,
  };
}

function renderView(item: ConversationItem, streaming: boolean) {
  return render(
    <ConversationView conversation={item} streaming={streaming} onStop={() => {}} focusTick={0} />,
  );
}

const liveSession: HarnessSession = {
  session_id: 's2',
  thread_id: 't1',
  dir: 'C:/work/transcript',
  status: 'running',
  mode: 'agent',
  prompt: 'Add a test',
  turns_used: 3,
  started_at_ms: 3_000,
  current_stage: 'tools',
};

describe('ConversationView follow-up transcript continuity', () => {
  beforeAll(() => {
    // jsdom has no smooth scrolling implementation.
    Element.prototype.scrollTo = () => {};
    Element.prototype.scrollIntoView = () => {};
  });

  beforeEach(() => {
    projectThread.mockReset();
    history.mockReset();
    listSessions.mockReset();
    listQueue.mockReset();
    history.mockResolvedValue([]);
    listSessions.mockResolvedValue([liveSession]);
    listQueue.mockResolvedValue([]);
    globalEventBus.clear();
  });

  afterEach(() => {
    cleanup();
    globalEventBus.clear();
  });

  it('keeps the earlier answer while the follow-up is still streaming', async () => {
    projectThread.mockResolvedValue([firstTurn(), secondTurnInterim()]);

    renderView(conversation({ dir: 'C:/work/transcript-stream' }), true);

    await waitFor(() => expect(screen.getByText('Add a test for that')).toBeTruthy());
    expect(screen.getByText(ANSWER)).toBeTruthy();
    expect(screen.getAllByText(ANSWER)).toHaveLength(1);
  });

  it('keeps the earlier answer visible while the follow-up finishes its reply', async () => {
    projectThread.mockResolvedValue([firstTurn(), secondTurn()]);

    renderView(conversation(), true);

    await waitFor(() => expect(screen.getByText(SECOND_ANSWER)).toBeTruthy());
    expect(screen.getByText(ANSWER)).toBeTruthy();
    // The accepted answer is prose, not part of the collapsed work trace, so
    // exactly one copy is rendered.
    expect(screen.getAllByText(ANSWER)).toHaveLength(1);
    expect(screen.getByText(ANSWER).closest('.haru-trace-content')).toBeNull();
    // The earlier tool work is still on screen as its one-line call.
    expect(screen.getByText('parser.test.ts')).toBeTruthy();
    expect(screen.getByText('Add a test for that')).toBeTruthy();
    expect(screen.getByText('Fix the parser', { selector: '.haw-bubble-user' })).toBeTruthy();
  });

  it('surfaces an actionable vision failure instead of hiding it in the tool trace', async () => {
    projectThread.mockResolvedValue([visionFailureTurn()]);

    renderView(
      conversation({ sessionId: 's2', sessionIds: ['s2'], status: 'failed', running: false }),
      false,
    );

    await waitFor(() =>
      expect(screen.getByText(/image_url is not supported by this model/)).toBeTruthy(),
    );
    expect(screen.getByText('Run stopped')).toBeTruthy();
    expect(screen.getAllByText(/vision-capable model/).length).toBeGreaterThan(0);
    expect(
      screen.getByRole('button', { name: 'Resend image with this model' }),
    ).toBeTruthy();
    // The failure is a real banner, not a row inside the tool trace.
    expect(
      screen.getByText(/image_url is not supported by this model/).closest('.haru-trace-content'),
    ).toBeNull();
    expect(screen.getByText('ui.png')).toBeTruthy();
  });

  it('contains one malformed rich message without erasing the thread', async () => {
    projectThread.mockResolvedValue([badRichTurn()]);

    renderView(conversation({ dir: 'C:/work/transcript-bad-rich', sessionId: 's1', sessionIds: ['s1'], status: 'completed', running: false }), false);

    await waitFor(() => expect(screen.getByText('Keep this visible')).toBeTruthy());
    // The failing row keeps its plain text and says only that the rich view is
    // unavailable; the next row is still rendered.
    expect(screen.getAllByText('__BAD_RICH__').length).toBeGreaterThan(0);
    expect(screen.getByText(/Rich view unavailable/)).toBeTruthy();
    expect(screen.getByText('And this after it')).toBeTruthy();
    expect(screen.queryByText(/Thread error/)).toBeNull();
  });

  it('treats wrong-shaped persisted arrays as empty instead of throwing', async () => {
    projectThread.mockResolvedValue([malformedPartsTurn()]);

    renderView(conversation({ dir: 'C:/work/transcript-malformed', sessionId: 's1', sessionIds: ['s1'], status: 'completed', running: false }), false);

    await waitFor(() => expect(screen.getByText('Still readable')).toBeTruthy());
    expect(screen.queryByText(/Thread error/)).toBeNull();
  });

  it('keeps the earlier answer after the thread is reopened', async () => {
    projectThread.mockResolvedValue([firstTurn(), secondTurn()]);
    const view = renderView(conversation({ dir: 'C:/work/transcript-reopen' }), false);

    await waitFor(() => expect(screen.getByText(ANSWER)).toBeTruthy());
    view.unmount();

    // Reopen the same thread: the read is served again from the persisted
    // projection rather than from a live stream.
    projectThread.mockResolvedValue([firstTurn(), secondTurn({ status: 'completed', ended_at_ms: 4_000 })]);
    renderView(conversation({ dir: 'C:/work/transcript-reopen', running: false }), false);

    await waitFor(() => expect(screen.getAllByText(ANSWER)).toHaveLength(1));
    expect(screen.getByText(SECOND_ANSWER)).toBeTruthy();
    expect(screen.getByText('Add a test for that')).toBeTruthy();
  });

  it('renders every flat-history row when an older host omits seq', async () => {
    // The projection has not caught up yet, so the view falls back to
    // `harness_history`. An older host does not attach `seq`; rows must still
    // get distinct keys instead of all collapsing onto `session:undefined`.
    projectThread.mockResolvedValue([]);
    history.mockResolvedValue([
      { session_id: 's1', started_at_ms: 1_000, goal: 'g', role: 'user', content: 'Earlier question', ts: 1_000 },
      { session_id: 's1', started_at_ms: 1_000, goal: 'g', role: 'assistant', content: ANSWER, ts: 1_100 },
    ] as unknown as HistoryMessage[]);
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});

    try {
      renderView(conversation({ dir: 'C:/work/transcript-fallback', running: false }), false);

      await waitFor(() => expect(screen.getByText(ANSWER)).toBeTruthy());
      expect(screen.getByText('Earlier question')).toBeTruthy();
      expect(
        errorSpy.mock.calls.some((args) => String(args[0]).includes('same key')),
      ).toBe(false);
    } finally {
      errorSpy.mockRestore();
    }
  });

  it('applies live deltas from a follow-up session added to the thread', async () => {
    projectThread.mockResolvedValue([firstTurn()]);
    const view = renderView(
      conversation({ dir: 'C:/work/transcript-new-session', sessionId: 's1', sessionIds: ['s1'] }),
      true,
    );
    await waitFor(() => expect(screen.getByText(ANSWER)).toBeTruthy());

    // The follow-up started: the thread now owns s2 while `sessionId` (the
    // latest at mount) is still s1. The subscription must cover the whole set.
    view.rerender(
      <ConversationView
        conversation={conversation({
          dir: 'C:/work/transcript-new-session',
          sessionId: 's1',
          sessionIds: ['s1', 's2'],
        })}
        streaming
        onStop={() => {}}
        focusTick={0}
      />,
    );
    act(() => {
      globalEventBus.emit('session.text.delta', { session_id: 's2', text: 'live from the follow-up' });
    });

    await waitFor(() => expect(screen.getByText('live from the follow-up')).toBeTruthy());
  });

  it('hides Steer once reconciliation proves the run terminal', async () => {
    projectThread.mockResolvedValue([firstTurn()]);
    // No live session and no queued task: the authoritative read says stale.
    listSessions.mockResolvedValue([]);
    listQueue.mockResolvedValue([]);

    renderView(conversation({ dir: 'C:/work/transcript-stale', status: 'running', running: true }), true);

    await waitFor(() =>
      expect(screen.getByText(/backend reports no live run/i)).toBeTruthy(),
    );
    expect(screen.queryByText('Steer')).toBeNull();
    expect(screen.getByRole('button', { name: /check status/i })).toBeTruthy();
  });

  it('repairs a missed transcript update when the window regains focus', async () => {
    const dir = 'C:/work/transcript-focus';
    projectThread.mockResolvedValue([firstTurn()]);
    renderView(conversation({ dir, running: false }), false);
    await waitFor(() => expect(screen.getByText(ANSWER)).toBeTruthy());

    // No session event is delivered for the follow-up: only a wake can repair it.
    projectThread.mockResolvedValue([firstTurn(), secondTurn({ status: 'completed', ended_at_ms: 4_000 })]);
    act(() => {
      window.dispatchEvent(new Event('focus'));
    });

    await waitFor(() => expect(screen.getByText(SECOND_ANSWER)).toBeTruthy());
  });
});
