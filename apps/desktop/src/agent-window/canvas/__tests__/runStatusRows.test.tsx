import { cleanup, render, screen, waitFor } from '@testing-library/react';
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

function run(
  sessionId: string,
  taskSeq: number,
  status = 'completed',
  over: Partial<HarnessTaskSection> = {},
): HarnessTaskSection {
  const terminal = status !== 'running';
  return {
    task_seq: taskSeq,
    session_id: sessionId,
    thread_id: 't1',
    goal: `Goal ${sessionId}`,
    status,
    started_at_ms: taskSeq * 1_000,
    ended_at_ms: terminal ? taskSeq * 1_000 + 500 : null,
    turns_used: 1,
    files_changed: [],
    messages: [
      { seq: 1, role: 'user', content: `Goal ${sessionId}`, ts: taskSeq * 1_000 },
      {
        seq: 2,
        role: 'assistant',
        content: `Answer ${sessionId}`,
        ts: taskSeq * 1_000 + 100,
      },
    ],
    ...over,
  };
}

function conversation(over: Partial<ConversationItem> = {}): ConversationItem {
  return {
    sessionId: 's1',
    threadId: 't1',
    sessionIds: ['s1'],
    dir: 'C:/work/run-status',
    title: 'Run status',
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

describe('ConversationView run status rows', () => {
  beforeAll(() => {
    Element.prototype.scrollTo = () => {};
    Element.prototype.scrollIntoView = () => {};
  });

  beforeEach(() => {
    projectThread.mockReset();
    history.mockReset();
    history.mockResolvedValue([]);
    globalEventBus.clear();
  });

  afterEach(() => {
    cleanup();
    globalEventBus.clear();
  });

  it('renders the answer without a completed lifecycle row', async () => {
    projectThread.mockResolvedValue([run('s1', 1)]);

    const view = renderView(conversation({ dir: 'C:/work/run-status-completed' }));

    await waitFor(() => expect(screen.getByText('Answer s1')).toBeTruthy());
    expect(screen.queryByText('Run completed')).toBeNull();
    expect(view.container.querySelectorAll('.haw-conv-item-run')).toHaveLength(0);
    expect(view.container.querySelectorAll('.haw-run-status-row')).toHaveLength(0);
  });

  it('keeps the failure banner instead of a failed lifecycle row', async () => {
    projectThread.mockResolvedValue([
      run('s1', 1, 'failed', { error: 'provider request rejected' }),
    ]);

    renderView(conversation({ dir: 'C:/work/run-status-failed' }));

    await waitFor(() => expect(screen.getByText('Answer s1')).toBeTruthy());
    expect(screen.queryByText('Run failed')).toBeNull();
    expect(document.querySelector('.haw-run-status-row')).toBeNull();
    const banner = screen.getByRole('alert');
    expect(banner.textContent).toMatch(/Run stopped/);
    expect(banner.textContent).toMatch(/provider request rejected/);
  });

  it('does not print stopped or interrupted lifecycle rows', async () => {
    projectThread.mockResolvedValue([
      run('s1', 1, 'aborted', { error: 'Session aborted by user.' }),
      run('s2', 2, 'interrupted'),
    ]);

    renderView(
      conversation({
        dir: 'C:/work/run-status-terminal',
        sessionId: 's2',
        sessionIds: ['s1', 's2'],
      }),
    );

    await waitFor(() => expect(screen.getByText('Answer s2')).toBeTruthy());
    expect(screen.getByText('Answer s1')).toBeTruthy();
    expect(document.querySelectorAll('.haw-run-status-row')).toHaveLength(0);
  });

  it('keeps one quiet transcript across follow-ups and a reopen', async () => {
    projectThread.mockResolvedValue([run('s1', 1), run('s2', 2)]);
    const first = renderView(
      conversation({
        dir: 'C:/work/run-status-reopen',
        sessionId: 's2',
        sessionIds: ['s1', 's2'],
      }),
    );

    await waitFor(() => expect(screen.getByText('Answer s2')).toBeTruthy());
    expect(screen.getByText('Answer s1')).toBeTruthy();
    expect(document.querySelectorAll('.haw-run-status-row')).toHaveLength(0);
    first.unmount();

    renderView(
      conversation({
        dir: 'C:/work/run-status-reopen',
        sessionId: 's2',
        sessionIds: ['s1', 's2'],
      }),
    );

    await waitFor(() => expect(screen.getByText('Answer s2')).toBeTruthy());
    expect(screen.getByText('Answer s1')).toBeTruthy();
    expect(document.querySelectorAll('.haw-run-status-row')).toHaveLength(0);
  });

  it('shows run timing and throughput at the end of a run, and hides feedback by default', async () => {
    const now = Date.now();
    projectThread.mockResolvedValue([
      run('s1', 1, 'completed', {
        messages: [
          { seq: 1, role: 'user', content: 'Goal s1', ts: now },
          {
            seq: 2,
            role: 'assistant',
            content: 'Answer s1',
            ts: now + 100,
            usage: { completion_tokens: 120, total_tokens: 900 },
          },
        ],
      }),
    ]);

    renderView(conversation({ dir: 'C:/work/run-status-metrics' }));

    await waitFor(() => expect(screen.getByText('Answer s1')).toBeTruthy());
    const stats = document.querySelector('.haw-msg-stats');
    expect(stats).not.toBeNull();
    expect(stats?.textContent).toContain('500ms');
    expect(stats?.textContent).toContain('tok/s');
    expect(document.querySelector('.haw-feedback')).toBeNull();
    expect(screen.queryByText('Did Aleph get the work done?')).toBeNull();
  });
});
