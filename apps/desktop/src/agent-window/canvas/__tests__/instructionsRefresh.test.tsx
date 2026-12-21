import { render, waitFor } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import ConversationView from '../ConversationView';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import { harnessThreadMarkerList } from '../../../lib/api/markers';
import type { ConversationItem } from '../../conversations/useConversations';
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

vi.mock('../../../lib/api/harness', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/harness')>();
  return {
    ...actual,
    harnessProjectThread: vi.fn().mockResolvedValue([]),
    harnessHistory: vi.fn().mockResolvedValue([]),
  };
});

vi.mock('../../../lib/api/checkpoints', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/checkpoints')>();
  return { ...actual, harnessCheckpointList: vi.fn().mockResolvedValue([]) };
});

// The header pill reads live job/run stores that are unrelated to this test and
// are not seeded by it.
vi.mock('../../chrome/WorkPill', () => ({ default: () => null }));

const conversation: ConversationItem = {
  sessionId: 's2',
  threadId: 't1',
  sessionIds: ['s1', 's2'],
  dir: 'C:/work',
  title: 'Thread',
  status: 'completed',
  startedAtMs: 0,
  running: false,
};

const markerList = vi.mocked(harnessThreadMarkerList);

function renderView() {
  return render(
    <ConversationView conversation={conversation} streaming={false} onStop={() => {}} focusTick={0} />,
  );
}

describe('ConversationView instructions marker refresh', () => {
  beforeAll(() => {
    // jsdom has no smooth scrolling implementation.
    Element.prototype.scrollTo = () => {};
    Element.prototype.scrollIntoView = () => {};
  });

  beforeEach(() => {
    markerList.mockClear();
    globalEventBus.clear();
  });

  afterEach(() => globalEventBus.clear());

  it('refreshes markers for a session or thread in the open conversation and ignores others', async () => {
    renderView();
    await waitFor(() => expect(markerList).toHaveBeenCalledTimes(1));

    globalEventBus.emit('session.instructions.updated', { session_id: 's1', thread_id: 't1' });
    await waitFor(() => expect(markerList).toHaveBeenCalledTimes(2));

    globalEventBus.emit('session.instructions.updated', { session_id: 's2' });
    await waitFor(() => expect(markerList).toHaveBeenCalledTimes(3));

    globalEventBus.emit('session.instructions.updated', { session_id: 'other', thread_id: 't2' });
    await new Promise((resolve) => window.setTimeout(resolve, 50));
    expect(markerList).toHaveBeenCalledTimes(3);
  });

  it('stops refreshing after unmount', async () => {
    const view = renderView();
    await waitFor(() => expect(markerList).toHaveBeenCalledTimes(1));

    view.unmount();
    globalEventBus.emit('session.instructions.updated', { thread_id: 't1' });
    await new Promise((resolve) => window.setTimeout(resolve, 50));
    expect(markerList).toHaveBeenCalledTimes(1);
  });
});
