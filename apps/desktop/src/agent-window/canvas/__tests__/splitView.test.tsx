/**
 * Split conversation view: the canvas keeps the primary pane mounted, opens a
 * second full conversation beside it, routes focus and the composer focus tick
 * to the focused pane, and falls back cleanly when a restored right pane is
 * gone. SplitPanes itself is covered for keyboard, drag and the stacked
 * breakpoint.
 */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { abortMock } = vi.hoisted(() => ({ abortMock: vi.fn().mockResolvedValue(undefined) }));

vi.mock('../../../lib/api/harness', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/harness')>();
  return { ...actual, harnessAbort: abortMock };
});

vi.mock('../ConversationView', () => ({
  default: ({
    conversation,
    streaming,
    onStop,
    focusTick,
    pane,
    splitActive,
    focused,
    onSplit,
    onClosePane,
  }: {
    conversation: { threadId: string; title: string };
    streaming: boolean;
    onStop: () => void;
    focusTick: number;
    pane?: 'primary' | 'secondary';
    splitActive?: boolean;
    focused?: boolean;
    onSplit?: () => void;
    onClosePane?: () => void;
  }) => (
    <div
      data-testid={`conv-${conversation.threadId}`}
      data-pane={pane}
      data-focused={String(Boolean(focused))}
      data-focus-tick={focusTick}
      data-split-active={String(Boolean(splitActive))}
      data-streaming={String(streaming)}
    >
      <span>{conversation.title}</span>
      {onSplit && <button type="button" onClick={onSplit}>toggle split</button>}
      {onStop && <button type="button" onClick={onStop}>stop run</button>}
      {onClosePane && <button type="button" onClick={onClosePane}>close pane</button>}
    </div>
  ),
}));

import Canvas from '../Canvas';
import SplitPanes from '../SplitPanes';
import { useAgentWindowStore, type SplitViewState } from '../../agentStore';
import { useAgentPrefs } from '../../prefs';
import type { ConversationItem } from '../../conversations/useConversations';

function conversation(threadId: string, over: Partial<ConversationItem> = {}): ConversationItem {
  return {
    sessionId: `s-${threadId}`,
    threadId,
    sessionIds: [`s-${threadId}`],
    dir: '/p',
    title: `Thread ${threadId}`,
    status: 'completed',
    startedAtMs: 1,
    running: false,
    ...over,
  };
}

const SINGLE: SplitViewState = {
  active: false,
  ratio: 0.5,
  secondaryConversationId: null,
  focusedPane: 'primary',
};

function renderCanvas(conversations: ConversationItem[], focusTick = 0) {
  return render(
    <Canvas
      conversations={conversations}
      streaming={false}
      onStop={() => {}}
      focusTick={focusTick}
      loading={false}
    />,
  );
}

beforeEach(() => {
  useAgentWindowStore.setState({
    view: 'conversation',
    openConversationId: 't1',
    split: SINGLE,
    navStack: [{ view: 'conversation', conversationId: 't1' }],
    navIndex: 0,
    pending: [],
    closedThreadIds: [],
  });
  useAgentPrefs.setState({
    splitActive: false,
    splitRatio: 0.5,
    splitSecondaryConversationId: null,
  });
  abortMock.mockClear();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('canvas split view', () => {
  beforeEach(() => {
    vi.stubGlobal('ResizeObserver', class {
      observe() {}
      unobserve() {}
      disconnect() {}
    });
  });
  it('renders two full panes and marks the focused one', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    renderCanvas([conversation('t1'), conversation('t2')]);

    const left = await screen.findByTestId('conv-t1');
    const right = await screen.findByTestId('conv-t2');
    expect(left).toHaveAttribute('data-pane', 'primary');
    expect(right).toHaveAttribute('data-pane', 'secondary');
    expect(left).toHaveAttribute('data-focused', 'false');
    expect(right).toHaveAttribute('data-focused', 'true');
    expect(screen.getAllByRole('button', { name: 'toggle split' })).toHaveLength(1);
    const workspace = document.querySelector('.haw-review-drawer');
    expect(workspace).toBeInTheDocument();
    expect(workspace?.closest('.haw-split-pane')).toBeNull();
    expect(screen.getByRole('separator', { name: 'Resize split panes' })).toHaveAttribute(
      'aria-valuenow',
      '50',
    );
  });

  it('keeps one pane and opens the split from the header toggle', async () => {
    renderCanvas([conversation('t1'), conversation('t2')]);

    const left = await screen.findByTestId('conv-t1');
    expect(screen.queryByRole('separator', { name: 'Resize split panes' })).not.toBeInTheDocument();
    fireEvent.click(within(left).getByRole('button', { name: 'toggle split' }));

    expect(useAgentWindowStore.getState().split.active).toBe(true);
    expect(await screen.findByText('Choose a session')).toBeInTheDocument();
  });

  it('closing the right pane returns to the single view', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    renderCanvas([conversation('t1'), conversation('t2')]);

    const right = await screen.findByTestId('conv-t2');
    fireEvent.click(within(right).getByRole('button', { name: 'close pane' }));

    expect(useAgentWindowStore.getState().split.active).toBe(false);
    expect(await screen.findByTestId('conv-t1')).toBeInTheDocument();
    expect(screen.queryByTestId('conv-t2')).not.toBeInTheDocument();
  });

  it('focus follows a click into either pane', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    renderCanvas([conversation('t1'), conversation('t2')]);

    const left = await screen.findByTestId('conv-t1');
    fireEvent.pointerDown(left);
    expect(useAgentWindowStore.getState().split.focusedPane).toBe('primary');
  });

  it('delivers the composer focus tick only to the focused pane, once', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    const view = (tick: number) => (
      <Canvas
        conversations={[conversation('t1'), conversation('t2')]}
        streaming={false}
        onStop={() => {}}
        focusTick={tick}
        loading={false}
      />
    );
    const { rerender } = render(view(0));
    await screen.findByTestId('conv-t1');

    rerender(view(9));
    await waitFor(() =>
      expect(screen.getByTestId('conv-t2')).toHaveAttribute('data-focus-tick', '9'),
    );
    expect(screen.getByTestId('conv-t1')).toHaveAttribute('data-focus-tick', '0');

    // Moving focus later must not replay the old tick into the other composer.
    act(() => useAgentWindowStore.getState().focusSplitPane('primary'));
    expect(screen.getByTestId('conv-t1')).toHaveAttribute('data-focus-tick', '0');
  });

  it('gives each pane its own run state and stop target', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.5, secondaryConversationId: 't2', focusedPane: 'secondary' },
    });
    renderCanvas([
      conversation('t1'),
      conversation('t2', { status: 'running', running: true }),
    ]);

    const right = await screen.findByTestId('conv-t2');
    expect(right).toHaveAttribute('data-streaming', 'true');
    expect(screen.getByTestId('conv-t1')).toHaveAttribute('data-streaming', 'false');

    fireEvent.click(within(right).getByRole('button', { name: 'stop run' }));
    await waitFor(() => expect(abortMock).toHaveBeenCalledWith('s-t2'));
  });

  it('the right pane picker opens a chosen session in the split', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.5, secondaryConversationId: null, focusedPane: 'secondary' },
    });
    renderCanvas([conversation('t1'), conversation('t2')]);

    fireEvent.click(await screen.findByRole('button', { name: /Thread t2/ }));
    expect(useAgentWindowStore.getState().split.secondaryConversationId).toBe('t2');
    expect(await screen.findByTestId('conv-t2')).toBeInTheDocument();
  });

  it('a restored right pane whose session is gone falls back to single view', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.6, secondaryConversationId: 'gone', focusedPane: 'secondary' },
    });
    renderCanvas([conversation('t1')]);

    await waitFor(() => expect(useAgentWindowStore.getState().split.active).toBe(false));
    expect(useAgentWindowStore.getState().split.ratio).toBe(0.6);
    expect(await screen.findByTestId('conv-t1')).toBeInTheDocument();
  });
});

describe('split panes', () => {
  const renderPanes = (over: { ratio?: number; onRatioCommit?: (ratio: number) => void } = {}) =>
    render(
      <SplitPanes
        active
        ratio={over.ratio ?? 0.5}
        onRatioCommit={over.onRatioCommit ?? (() => {})}
        primary={<div>left pane</div>}
        secondary={<div>right pane</div>}
      />,
    );

  it('supports keyboard resizing with clamping and Home/End', () => {
    const onRatioCommit = vi.fn();
    renderPanes({ ratio: 0.5, onRatioCommit });
    const divider = screen.getByRole('separator', { name: 'Resize split panes' });

    fireEvent.keyDown(divider, { key: 'ArrowRight' });
    expect(onRatioCommit).toHaveBeenLastCalledWith(0.52);
    fireEvent.keyDown(divider, { key: 'ArrowLeft' });
    expect(onRatioCommit).toHaveBeenLastCalledWith(0.48);
    fireEvent.keyDown(divider, { key: 'Home' });
    expect(onRatioCommit).toHaveBeenLastCalledWith(0.3);
    fireEvent.keyDown(divider, { key: 'End' });
    expect(onRatioCommit).toHaveBeenLastCalledWith(0.7);
    fireEvent.doubleClick(divider);
    expect(onRatioCommit).toHaveBeenLastCalledWith(0.5);
  });

  it('clamps keyboard steps at the 30/70 bounds', () => {
    const onRatioCommit = vi.fn();
    renderPanes({ ratio: 0.69, onRatioCommit });
    fireEvent.keyDown(screen.getByRole('separator', { name: 'Resize split panes' }), {
      key: 'ArrowRight',
    });
    expect(onRatioCommit).toHaveBeenLastCalledWith(0.7);
  });

  it('writes widths directly while dragging and commits once on release', () => {
    const onRatioCommit = vi.fn();
    renderPanes({ ratio: 0.5, onRatioCommit });
    const divider = screen.getByRole('separator', { name: 'Resize split panes' });
    const container = divider.closest('.haw-split') as HTMLElement;
    vi.spyOn(container, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      top: 0,
      width: 1000,
      height: 500,
      right: 1000,
      bottom: 500,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    fireEvent.pointerDown(divider, { button: 0, pointerId: 1, clientX: 500 });
    fireEvent.pointerMove(divider, { pointerId: 1, clientX: 650 });

    // The live drag never touched the store, but the DOM is already 65/35.
    expect(onRatioCommit).not.toHaveBeenCalled();
    expect((screen.getByText('left pane').parentElement as HTMLElement).style.flexGrow).toBe('0.65');

    fireEvent.pointerUp(divider, { pointerId: 1, clientX: 700 });
    expect(onRatioCommit).toHaveBeenCalledTimes(1);
    expect(onRatioCommit).toHaveBeenLastCalledWith(0.7);
  });

  it('stacks the panes below the canvas breakpoint', () => {
    class ResizeObserverMock {
      static instances: ResizeObserverMock[] = [];
      callback: ResizeObserverCallback;
      constructor(callback: ResizeObserverCallback) {
        this.callback = callback;
        ResizeObserverMock.instances.push(this);
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    }
    vi.stubGlobal('ResizeObserver', ResizeObserverMock);
    renderPanes();

    const container = document.querySelector('.haw-split') as HTMLElement;
    Object.defineProperty(container, 'clientWidth', { value: 800, configurable: true });
    act(() => {
      ResizeObserverMock.instances[ResizeObserverMock.instances.length - 1]?.callback(
        [],
        {} as ResizeObserver,
      );
    });

    expect(container.className).toContain('is-stacked');
    expect(screen.getByRole('separator', { name: 'Resize split panes' })).toHaveAttribute(
      'aria-orientation',
      'horizontal',
    );
    Object.defineProperty(container, 'clientWidth', { value: 1009, configurable: true });
    act(() => {
      ResizeObserverMock.instances[ResizeObserverMock.instances.length - 1]?.callback([], {} as ResizeObserver);
    });
    const divider = screen.getByRole('separator', { name: 'Resize split panes' });
    expect(divider).toHaveAttribute('aria-orientation', 'vertical');
    expect(divider).toHaveAttribute('aria-valuemin', '40');
    expect(divider).toHaveAttribute('aria-valuemax', '60');
  });
});
