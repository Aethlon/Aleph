import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import ConversationView from '../ConversationView';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import type { ConversationItem } from '../../conversations/useConversations';
import type { HarnessTaskSection } from '../../../lib/api/harness';
import type { ThreadMarker } from '../../../lib/api/markers';
import { RUN_FIXTURES } from '../../../packages/agent-ui/fixtures/runs';
import type { ReactNode } from 'react';

vi.mock('react-resizable-panels', () => ({
  usePanelRef: () => ({ current: null }),
}));

vi.mock('../../../packages/ui/primitives/resizable', () => ({
  ResizablePanelGroup: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ResizablePanel: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ResizableHandle: () => <div />,
}));

let markerList: ThreadMarker[] = [];

vi.mock('../../../lib/api/markers', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/markers')>();
  return {
    ...actual,
    harnessThreadMarkerList: vi.fn(() => Promise.resolve(markerList)),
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
    harnessListSessions: (...args: unknown[]) => listSessions(...args),
    harnessListQueue: (...args: unknown[]) => listQueue(...args),
    harnessAttachmentPreview: vi.fn().mockResolvedValue(null),
  };
});

vi.mock('../../../lib/api/checkpoints', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/checkpoints')>();
  return { ...actual, harnessCheckpointList: vi.fn().mockResolvedValue([]) };
});

vi.mock('../../chrome/WorkPill', () => ({ default: () => null }));

vi.mock('../../../components/chat/render-markdown', () => ({
  Markdown: ({ children }: { children: ReactNode }) => <div>{children}</div>,
}));

let caseSeq = 0;
let caseDir = 'C:/work/reply-visibility';

function conversation(over: Partial<ConversationItem> = {}): ConversationItem {
  return {
    sessionId: 's1',
    threadId: 't1',
    sessionIds: ['s1'],
    dir: caseDir,
    title: 'Reply visibility',
    status: 'completed',
    startedAtMs: 1_000,
    running: false,
    ...over,
  };
}

function renderView(item: ConversationItem, streaming = false) {
  return render(
    <ConversationView conversation={item} streaming={streaming} onStop={() => {}} focusTick={0} />,
  );
}

describe('ConversationView reply visibility', () => {
  beforeAll(() => {
    Element.prototype.scrollTo = () => {};
    Element.prototype.scrollIntoView = () => {};
  });

  beforeEach(() => {
    // The thread projection cache is keyed by dir + thread; a fresh dir per
    // test keeps one test's sections out of the next.
    caseDir = `C:/work/reply-visibility-${++caseSeq}`;
    projectThread.mockReset();
    history.mockReset();
    listSessions.mockReset();
    listQueue.mockReset();
    markerList = [];
    history.mockResolvedValue([]);
    listSessions.mockResolvedValue([
      {
        session_id: 's2',
        thread_id: 't1',
        dir: caseDir,
        status: 'running',
        mode: 'agent',
        prompt: 'Second turn',
        turns_used: 1,
        started_at_ms: 3_000,
      },
    ]);
    listQueue.mockResolvedValue([]);
    globalEventBus.clear();
  });

  afterEach(() => {
    cleanup();
    globalEventBus.clear();
  });

  it('renders the answer even when the turn also carries events', async () => {
    projectThread.mockResolvedValue([RUN_FIXTURES.completed.section]);
    renderView(conversation());

    await waitFor(() =>
      expect(screen.getByText('The parser now handles quoted strings.')).toBeTruthy(),
    );
    expect(
      screen.getByText('The parser now handles quoted strings.').closest('.haru-trace-content'),
    ).toBeNull();
    // The lifecycle line is not part of the chat; the answer stands alone.
    expect(screen.queryByText('Run completed')).toBeNull();
  });

  it('does not fold an answer that lives only in message events into the trace', async () => {
    projectThread.mockResolvedValue([RUN_FIXTURES['events-only'].section]);
    renderView(conversation());

    await waitFor(() =>
      expect(screen.getByText('Renamed oldName to newName in 3 files.')).toBeTruthy(),
    );
    expect(
      screen.getByText('Renamed oldName to newName in 3 files.').closest('.haru-trace-content'),
    ).toBeNull();
  });

  it('keeps the partial answer of a stopped run without a lifecycle line', async () => {
    projectThread.mockResolvedValue([RUN_FIXTURES.stopped.section]);
    renderView(conversation({ status: 'aborted' }));

    await waitFor(() =>
      expect(screen.getByText(/Partial answer before the stop/)).toBeTruthy(),
    );
    expect(document.querySelector('.haw-run-status-row')).toBeNull();
    expect(screen.queryByText('Run completed')).toBeNull();
  });

  it('keeps a failed run’s banner and partial answer', async () => {
    projectThread.mockResolvedValue([RUN_FIXTURES.failed.section]);
    renderView(conversation({ status: 'failed' }));

    await waitFor(() => expect(screen.getByRole('alert')).toBeTruthy());
    expect(screen.queryByText('Run failed')).toBeNull();
    expect(screen.queryByText('Run completed')).toBeNull();
    expect(screen.getByText('I could not read the image with this model.')).toBeTruthy();
    expect(screen.getByText(/image_url is not supported by this model/)).toBeTruthy();
  });

  it('renders a model switch as one short line instead of a checkpoint card', async () => {
    markerList = [RUN_FIXTURES['model-switched'].marker as ThreadMarker];
    projectThread.mockResolvedValue([RUN_FIXTURES['model-switched'].section]);
    renderView(conversation());

    await waitFor(() => expect(screen.getByText('Model switched')).toBeTruthy());
    expect(screen.getByText('gpt-5 → claude-sonnet-4')).toBeTruthy();
    expect(screen.queryByText('Model checkpoint')).toBeNull();
  });

  it('keeps the answer visible next to an image attachment', async () => {
    projectThread.mockResolvedValue([RUN_FIXTURES['image-attachment'].section]);
    renderView(conversation());

    await waitFor(() =>
      expect(screen.getByText('The mockup shows a two-column settings dialog.')).toBeTruthy(),
    );
    expect(screen.getByText('Describe the mockup')).toBeTruthy();
    expect(screen.getByTitle('mockup.png')).toBeTruthy();
  });

  it('holds the live reply across the terminal transition until it is persisted', async () => {
    const durable: HarnessTaskSection = {
      ...RUN_FIXTURES.completed.section,
      session_id: 's2',
      task_seq: 2,
      messages: [
        { seq: 1, role: 'user', content: 'Second turn', ts: 3_000 },
        { seq: 2, role: 'assistant', content: 'Earlier durable answer.', ts: 3_100 },
      ],
    };
    projectThread.mockResolvedValue([durable]);

    const view = renderView(conversation({ sessionId: 's2', running: true }), true);
    await waitFor(() => expect(screen.getByText('Earlier durable answer.')).toBeTruthy());

    act(() => {
      globalEventBus.emit('session.text.delta', {
        session_id: 's2',
        text: 'Live answer not yet saved.',
      });
    });
    await waitFor(() => expect(screen.getByText('Live answer not yet saved.')).toBeTruthy());

    // The run settles. The durable projection does not have the live text yet,
    // so clearing the live mirror here would lose the answer.
    view.rerender(
      <ConversationView
        conversation={conversation({ sessionId: 's2', running: false, status: 'completed' })}
        streaming={false}
        onStop={() => {}}
        focusTick={0}
      />,
    );
    await waitFor(() => expect(screen.getByText('Live answer not yet saved.')).toBeTruthy());
    expect(screen.getByText('Final reply')).toBeTruthy();

    // Once the durable row lands, the held copy is dropped: exactly one answer.
    projectThread.mockResolvedValue([
      {
        ...durable,
        status: 'completed',
        messages: [
          ...durable.messages,
          { seq: 3, role: 'assistant', content: 'Live answer not yet saved.', ts: 3_900 },
        ],
      },
    ]);
    act(() => {
      window.dispatchEvent(new Event('haru:thread-refresh'));
    });
    // The held copy disappears only once the durable row is in the transcript.
    await waitFor(() => expect(screen.queryByText('Final reply')).toBeNull());
    expect(screen.getAllByText('Live answer not yet saved.')).toHaveLength(1);
  });
});
