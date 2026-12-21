import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import ConversationView from '../ConversationView';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import type { ConversationItem } from '../../conversations/useConversations';
import type { HarnessTaskSection } from '../../../lib/api/harness';
import type { ReactNode } from 'react';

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

vi.mock('../../../lib/api/harness', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/harness')>();
  return {
    ...actual,
    harnessProjectThread: (...args: unknown[]) => projectThread(...args),
    harnessHistory: (...args: unknown[]) => history(...args),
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

/** One turn: a prompt, a trace-only assistant row, then the answer. */
function turn(sessionId: string, status = 'completed', over: Partial<HarnessTaskSection> = {}): HarnessTaskSection {
  return {
    task_seq: 1,
    session_id: sessionId,
    thread_id: 't1',
    goal: 'Read the file',
    status,
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 2,
    files_changed: [],
    messages: [
      { seq: 1, role: 'user', content: 'Read the file', ts: 1_000 },
      {
        seq: 2,
        role: 'assistant',
        content: '',
        ts: 1_100,
        parts: {
          tools: [{ call_id: 'c1', name: 'read_file', status: 'ok', arguments: { path: 'parser.ts' } }],
        },
      },
      { seq: 3, role: 'assistant', content: 'The parser is fine.', ts: 1_900 },
    ],
    ...over,
  };
}

function conversation(dir: string, over: Partial<ConversationItem> = {}): ConversationItem {
  return {
    sessionId: 's1',
    threadId: 't1',
    sessionIds: ['s1'],
    dir,
    title: 'Activity group',
    status: 'completed',
    startedAtMs: 1_000,
    running: false,
    ...over,
  };
}

function renderView(item: ConversationItem) {
  return render(
    <ConversationView conversation={item} streaming={false} onStop={() => {}} focusTick={0} />,
  );
}

describe('ConversationView activity group', () => {
  beforeAll(() => {
    Element.prototype.scrollTo = () => {};
    Element.prototype.scrollIntoView = () => {};
  });

  beforeEach(() => {
    projectThread.mockReset();
    history.mockReset();
    history.mockResolvedValue([]);
    globalEventBus.clear();
    // Monaco's clipboard service installs a click handler in this environment;
    // without a clipboard stub any click throws asynchronously. The write stub
    // also consumes the deferred the service hands it, so a later click's
    // cancel() settles instead of surfacing as an unhandled rejection.
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: {
        write: vi.fn((items: Array<{ data?: Record<string, unknown> }>) => {
          for (const item of items ?? []) {
            for (const value of Object.values(item?.data ?? {})) {
              if (value && typeof (value as Promise<unknown>).catch === 'function') {
                (value as Promise<unknown>).catch(() => {});
              }
            }
          }
          return Promise.resolve();
        }),
        writeText: vi.fn().mockResolvedValue(undefined),
      },
    });
    vi.stubGlobal(
      'ClipboardItem',
      class {
        constructor(public readonly data: Record<string, unknown>) {}
      },
    );
  });

  afterEach(() => {
    cleanup();
    globalEventBus.clear();
  });

  it('renders activity inline without a summary header', async () => {
    const dir = `C:/work/activity-group-${++caseSeq}`;
    const base = turn('s1');
    projectThread.mockResolvedValue([
      {
        ...base,
        messages: [
          base.messages[0],
          base.messages[1],
          {
            seq: 4,
            role: 'system',
            content: 'Indexed 12 files.',
            ts: 1_200,
            parts: { notice_title: 'Indexing', notice_detail: '{"indexed":12}' },
          },
          base.messages[2],
        ],
      },
    ]);
    renderView(conversation(dir));

    await waitFor(() => expect(screen.getByText('The parser is fine.')).toBeTruthy());
    // No group header, no count row: the tool line and the notice stand alone.
    expect(document.querySelector('.haw-activity')).toBeNull();
    expect(screen.queryByRole('button', { name: /Reading 1 file/i })).toBeNull();
    expect(document.querySelector('.haru-tool-trace')).toBeTruthy();
    expect(screen.getByText('Indexing')).toBeTruthy();
  });

  it('keeps a failed run readable without a lifecycle row', async () => {
    const dir = `C:/work/activity-group-failed-${++caseSeq}`;
    const base = turn('s1', 'failed', { error: 'provider request rejected' });
    projectThread.mockResolvedValue([
      {
        ...base,
        messages: [
          ...base.messages,
          {
            seq: 5,
            role: 'system',
            content: 'Provider request rejected.',
            ts: 2_100,
            parts: { notice_title: 'Provider', notice_detail: 'request rejected' },
          },
        ],
      },
    ]);
    renderView(conversation(dir, { status: 'failed' }));

    await waitFor(() => expect(screen.getByText('The parser is fine.')).toBeTruthy());
    // The "Run failed" lifecycle line is gone by default; the failure banner
    // and the provider notice remain the visible error surfaces.
    expect(screen.queryByText('Run failed')).toBeNull();
    expect(document.querySelector('.haw-run-status-row')).toBeNull();
    expect(screen.getByRole('alert')).toBeTruthy();
    expect(screen.getByText('Provider')).toBeTruthy();
  });

  it('renders a system-prompt message as a collapsible prompt block', async () => {
    const dir = `C:/work/system-prompt-${++caseSeq}`;
    const prompt = [
      'You are HARU, an expert developer working inside a project checkout.',
      '',
      '## Rules',
      '- Read before you write.',
      '- Keep the transcript quiet.',
    ].join('\n');
    const base = turn('s1');
    projectThread.mockResolvedValue([
      {
        ...base,
        messages: [
          {
            seq: 0,
            role: 'system',
            content: prompt,
            ts: 900,
            parts: { notice_title: 'System prompt', notice_detail: prompt },
          },
          ...base.messages,
        ],
      },
    ]);
    renderView(conversation(dir));

    const head = await screen.findByRole('button', { name: /^System prompt/ });
    expect(head).toHaveAttribute('aria-expanded', 'false');
    expect(document.querySelector('.haru-system-prompt-text')).toBeNull();

    fireEvent.click(head);
    expect(head).toHaveAttribute('aria-expanded', 'true');
    const pre = await screen.findByText(
      (_, element) => element?.tagName === 'PRE' && element.textContent === prompt,
    );
    expect(pre.className).toContain('haru-system-prompt-text');
  });
});
