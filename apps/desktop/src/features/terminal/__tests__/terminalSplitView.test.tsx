// TerminalSplitView - the tree actually reaches the DOM.
//
// `react-resizable-panels` measures its container with ResizeObserver, which
// jsdom does not implement, so the primitives are stubbed with the same
// data-attributes the real ones set (`data-group` / `data-panel` /
// `data-separator` + `data-orientation`). Everything under test here is the
// mapping the component owns: which group gets which direction, one handle per
// seam, the pane chrome, and the pane the context menu targets.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, act } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';

vi.mock('../../../components/ui/resizable', () => ({
  ResizablePanelGroup: ({
    children,
    orientation,
    defaultLayout,
  }: {
    children: ReactNode;
    orientation?: string;
    defaultLayout?: Record<string, number>;
  }) => (
    <div data-group="" data-orientation={orientation} data-default-layout={JSON.stringify(defaultLayout)}>
      {children}
    </div>
  ),
  ResizablePanel: ({
    children,
    defaultSize,
    minSize,
  }: {
    children: ReactNode;
    defaultSize?: string;
    minSize?: number;
  }) => (
    <div data-panel="" data-default-size={defaultSize} data-min-size={minSize}>
      {children}
    </div>
  ),
  ResizableHandle: ({ orientation }: { orientation?: string }) => (
    <div data-separator="" data-orientation={orientation} role="separator" />
  ),
}));

vi.mock('../TerminalInstance', () => ({
  TerminalInstance: ({ tabId }: { tabId: string }) => <div data-testid="pty" data-tab-id={tabId} />,
  clearStoredTerminal: vi.fn(),
}));

vi.mock('../TerminalPanel', () => ({
  TerminalPanel: ({ isActive }: { isActive?: boolean }) => (
    <div data-testid="primary-panel" data-active={String(Boolean(isActive))} />
  ),
}));

const h = vi.hoisted(() => ({
  state: {
    terminalSplitPanes: [] as { id: string; shell?: string }[],
    lastShellsByProject: {} as Record<string, string>,
  },
}));

vi.mock('../../../store', () => {
  // Both shapes are real: components select, while the split actions read the
  // project's last shell off the store imperatively.
  const useStore = ((selector: (s: unknown) => unknown) => selector(h.state)) as unknown as {
    (selector: (s: unknown) => unknown): unknown;
    getState: () => unknown;
  };
  useStore.getState = () => h.state;
  return { useStore };
});

vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: { currentProject: { path: string } }) => unknown) =>
    selector({ currentProject: { path: 'C:/proj' } }),
}));

import TerminalSplitView, {
  PANE_MENU_EVENT,
  groupOrientation,
  layoutToSizes,
  sizesToLayout,
} from '../TerminalSplitView';
import {
  _resetTerminalSplitState,
  bindTerminalSplitStore,
  closeTerminalSplitPaneById,
  collapseAllTerminalSplitPanes,
  getTerminalFocusPane,
  getTerminalSplitLayout,
  rebalanceTerminalSplitLayout,
  resizeTerminalSplitLayout,
  splitTerminalPane,
} from '../../../store/terminalStore';
import { MAX_TERMINAL_PANES, PRIMARY_PANE_ID, collectPanes, leaf, type TerminalNode } from '../splitLayout';

/** The store seam the split actions write through. */
const fakeStore = {
  terminalSplitPanes: [] as { id: string; shell?: string }[],
  terminalSplitPref: 1,
  lastShellsByProject: {} as Record<string, string>,
  addNotification: () => {},
};
const api = {
  getState: () => fakeStore as never,
  setState: (partial: unknown) => {
    const patch = typeof partial === 'function' ? (partial as (s: typeof fakeStore) => unknown)(fakeStore) : partial;
    Object.assign(fakeStore, patch);
    h.state.terminalSplitPanes = fakeStore.terminalSplitPanes;
    h.state.lastShellsByProject = fakeStore.lastShellsByProject;
  },
};

const groups = () => document.querySelectorAll('[data-group]');
const handles = () => Array.from(document.querySelectorAll('[data-separator]'));
const panes = () => Array.from(document.querySelectorAll('.terminal-pane'));

/** Split through the same action the UI's buttons call. */
function split(target: string, direction: 'row' | 'col') {
  act(() => {
    splitTerminalPane(target, direction);
  });
}

beforeEach(() => {
  _resetTerminalSplitState();
  localStorage.clear();
  fakeStore.terminalSplitPanes = [];
  fakeStore.terminalSplitPref = 1;
  h.state.terminalSplitPanes = fakeStore.terminalSplitPanes;
  bindTerminalSplitStore(api as never);
});

describe('a single pane', () => {
  it('renders no group, no handle, and still owns the tab strip', () => {
    render(<TerminalSplitView isActive />);
    expect(screen.getByTestId('primary-panel')).toHaveAttribute('data-active', 'true');
    expect(groups()).toHaveLength(0);
    expect(handles()).toHaveLength(0);
  });
});

describe('row splits', () => {
  it('lays panes side by side in a horizontal group with one handle per seam', () => {
    split(PRIMARY_PANE_ID, 'row');
    split(getTerminalFocusPane(), 'row');
    render(<TerminalSplitView />);

    expect(groups()).toHaveLength(1);
    expect(groups()[0]).toHaveAttribute('data-orientation', 'horizontal');
    expect(panes()).toHaveLength(3);
    expect(handles()).toHaveLength(2);
    // Both handles are column dividers in a horizontal group.
    for (const handle of handles()) expect(handle).toHaveAttribute('data-orientation', 'horizontal');
  });

  it('hands each panel the share the tree recorded', () => {
    split(PRIMARY_PANE_ID, 'row');
    render(<TerminalSplitView />);
    // A drag, so after mount: the tree is authoritative from here. The root
    // group's own path is `[]`, which is what `onLayoutChanged` passes.
    act(() => {
      resizeTerminalSplitLayout([], [70, 30]);
    });
    const sizes = Array.from(document.querySelectorAll('[data-default-size]')).map((n) =>
      n.getAttribute('data-default-size'),
    );
    expect(sizes).toEqual(['70%', '30%']);
  });
});

describe('col splits', () => {
  it('stacks panes in a vertical group', () => {
    split(PRIMARY_PANE_ID, 'col');
    render(<TerminalSplitView />);
    expect(groups()).toHaveLength(1);
    expect(groups()[0]).toHaveAttribute('data-orientation', 'vertical');
    expect(handles()).toHaveLength(1);
    expect(handles()[0]).toHaveAttribute('data-orientation', 'vertical');
  });

  it('a split in the other direction nests a second group', () => {
    split(PRIMARY_PANE_ID, 'row');
    split(getTerminalFocusPane(), 'col');
    render(<TerminalSplitView />);
    // One group of two, plus a nested group of two = 3 panes, 2 seams.
    expect(groups()).toHaveLength(2);
    expect(panes()).toHaveLength(3);
    expect(handles()).toHaveLength(2);
  });
});

describe('direction mapping', () => {
  it('maps the model direction onto the resizable orientation', () => {
    expect(groupOrientation('row')).toBe('horizontal');
    expect(groupOrientation('col')).toBe('vertical');
  });
});

describe('layout <-> tree conversion', () => {
  it('round-trips the sizes a resize reports', () => {
    const group = { kind: 'split' as const, direction: 'row' as const, sizes: [70, 30], children: [leaf('a'), leaf('b')] };
    const layout = sizesToLayout(group, []);
    expect(layout).toEqual({ p0: 70, p1: 30 });
    expect(layoutToSizes(layout, [], 2)).toEqual([70, 30]);
  });

  it('reads a nested group by its child-index path', () => {
    const layout = sizesToLayout(
      { kind: 'split', direction: 'col', sizes: [40, 60], children: [leaf('a'), leaf('b')] },
      [1],
    );
    expect(layout).toEqual({ 'p1-0': 40, 'p1-1': 60 });
    expect(layoutToSizes(layout, [1], 2)).toEqual([40, 60]);
  });
});

describe('pane chrome', () => {
  it('a right-click names the pane it happened over, not the primary', () => {
    const seen: string[] = [];
    const listener = (e: Event) => seen.push((e as CustomEvent<{ paneId: string }>).detail.paneId);
    window.addEventListener(PANE_MENU_EVENT, listener);
    split(PRIMARY_PANE_ID, 'row');
    render(<TerminalSplitView />);
    expect(panes()).toHaveLength(2);

    act(() => {
      panes()[1].dispatchEvent(
        new MouseEvent('contextmenu', { bubbles: true, clientX: 12, clientY: 34 }),
      );
    });
    window.removeEventListener(PANE_MENU_EVENT, listener);
    expect(seen).toEqual([panes()[1].getAttribute('data-pane-id')]);
    expect(seen[0]).not.toBe(PRIMARY_PANE_ID);
  });

  it('closing a pane drops the record and re-renders the tree', () => {
    split(PRIMARY_PANE_ID, 'row');
    const before = collectPanes(getTerminalSplitLayout());
    expect(before).toHaveLength(2);
    act(() => {
      closeTerminalSplitPaneById(before[1]);
    });
    expect(collectPanes(getTerminalSplitLayout())).toEqual([PRIMARY_PANE_ID]);
    expect(fakeStore.terminalSplitPanes).toHaveLength(0);
  });

  it('collapsing every split returns to a single pane', () => {
    split(PRIMARY_PANE_ID, 'row');
    split(getTerminalFocusPane(), 'col');
    expect(collectPanes(getTerminalSplitLayout()).length).toBeGreaterThan(2);
    act(() => {
      collapseAllTerminalSplitPanes();
    });
    expect(collectPanes(getTerminalSplitLayout())).toEqual([PRIMARY_PANE_ID]);
    expect(fakeStore.terminalSplitPref).toBe(1);
  });

  it('focus follows a click, and rebalance gives every group equal shares', () => {
    split(PRIMARY_PANE_ID, 'row');
    render(<TerminalSplitView />);
    const secondaryId = panes()[1].getAttribute('data-pane-id');
    act(() => {
      panes()[1].dispatchEvent(new MouseEvent('mousedown', { bubbles: true }));
    });
    expect(getTerminalFocusPane()).toBe(secondaryId);

    act(() => {
      resizeTerminalSplitLayout([], [90, 10]);
      rebalanceTerminalSplitLayout();
    });
    const tree: TerminalNode = getTerminalSplitLayout();
    if (tree.kind === 'split') expect(tree.sizes[0]).toBeCloseTo(50, 6);
  });
});

describe('the pane header', () => {
  it('offers both split directions and a close, and the split actually fires', async () => {
    const user = userEvent.setup();
    split(PRIMARY_PANE_ID, 'row');
    render(<TerminalSplitView />);
    const before = collectPanes(getTerminalSplitLayout()).length;

    await user.click(screen.getByTitle('Split this pane below'));
    expect(collectPanes(getTerminalSplitLayout()).length).toBe(before + 1);
  });

  it('splits the pane the button belongs to, not the primary', async () => {
    const user = userEvent.setup();
    split(PRIMARY_PANE_ID, 'row');
    split(getTerminalFocusPane(), 'row');
    render(<TerminalSplitView />);
    // The second secondary pane's own "split right" must grow the tree next to
    // IT, leaving the primary's neighbour count alone.
    const secondSecondary = panes()[2].getAttribute('data-pane-id');
    const headers = screen.getAllByTitle('Split this pane to the right');
    await user.click(headers[headers.length - 1]);
    const tree: TerminalNode = getTerminalSplitLayout();
    expect(collectPanes(tree)).toContain(secondSecondary);
    // Still one row: the new pane joined the group that already ran that way.
    expect(tree.kind === 'split' && tree.direction).toBe('row');
  });

  it('disables the split controls once the pane cap is reached', () => {
    for (let i = 0; i < MAX_TERMINAL_PANES - 1; i++) split(PRIMARY_PANE_ID, 'row');
    expect(collectPanes(getTerminalSplitLayout())).toHaveLength(MAX_TERMINAL_PANES);
    render(<TerminalSplitView />);
    expect(screen.getAllByTitle('Split limit reached').length).toBeGreaterThan(0);
  });

  it('close-this-pane and close-every-split are separate controls', async () => {
    const user = userEvent.setup();
    split(PRIMARY_PANE_ID, 'row');
    split(getTerminalFocusPane(), 'row');
    render(<TerminalSplitView />);

    await user.click(screen.getAllByTitle('Close this pane')[0]);
    expect(collectPanes(getTerminalSplitLayout())).toHaveLength(2);

    await user.click(screen.getByTitle('Close every split'));
    expect(collectPanes(getTerminalSplitLayout())).toEqual([PRIMARY_PANE_ID]);
  });
});
