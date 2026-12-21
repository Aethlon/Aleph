/**
 * The memory panel's promote / restore control.
 *
 * The panel is now reachable at two widths, and the affordance that moves it
 * between them has to live in the panel's own header - the style guide is
 * explicit that panel toggles are the panel's business and the titlebar is
 * navigation only. So this suite pins three things:
 *
 *  1. In the rail the header control maximizes: one click opens the whole panel
 *     as a `view:memory` workbench tab through the store's existing
 *     `openViewTab`, which is the same action every other surface uses.
 *  2. In the centre the same slot is a restore control, and restoring is the
 *     tab's close - the rail item is where the panel lives from then on.
 *  3. The panel is layout-agnostic: it takes its width from its host, and it
 *     collapses its own navigation rail when the host is too narrow for labels
 *     and content side by side. Every memory sub-view is a long table or a wide
 *     canvas, and all of them are now rendered both in a ~420px rail and across
 *     the whole stage.
 *
 * The sub-views are doubled: this is about the panel's chrome and its
 * degradation, not about any one table.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, fireEvent, cleanup, act } from '@testing-library/react';
import type { ReactElement } from 'react';

const h = vi.hoisted(() => ({
  openViewTab: [] as { id: string; name: string }[],
}));

vi.mock('../../../store', async () => {
  const { useSyncExternalStore } = await import('react');
  type Slice = { currentDir: string; openViewTab: (id: string, name: string) => void };
  const state: Slice = {
    currentDir: 'C:/p',
    openViewTab: (id, name) => { h.openViewTab.push({ id, name }); },
  };
  const subscribe = () => () => {};
  const useStore = Object.assign(
    (selector?: (s: Slice) => unknown) => {
      const s = useSyncExternalStore(subscribe, () => state, () => state);
      return selector ? selector(s) : s;
    },
    { getState: () => ({ ...state, addNotification: () => {} }), subscribe },
  );
  return { useStore };
});
vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: unknown) => unknown) =>
    selector({ indexVersion: 0, indexingStatus: 'idle', indexPhase: 'Idle', indexError: null }),
}));
vi.mock('../../../lib/api/memory', () => ({
  memoryApi: { getOverview: vi.fn().mockResolvedValue({ file_count: 2165, symbol_count: 31483, knowledge_count: 12 }) },
}));

// The twelve sub-views. Doubled so this suite cannot break when one of them
// grows a renderer of its own.
vi.mock('../PatternMemoryView', () => ({ PatternMemoryView: () => <div data-testid="sub-patterns" /> }));
vi.mock('../ConstraintView', () => ({ ConstraintView: () => <div data-testid="sub-constraints" /> }));
vi.mock('../EpisodicMemoryView', () => ({ EpisodicMemoryView: () => <div data-testid="sub-episodes" /> }));
vi.mock('../DecisionGraphView', () => ({ DecisionGraphView: () => <div data-testid="sub-decisions" /> }));
vi.mock('../ReasoningTrace', () => ({ ReasoningTrace: () => <div data-testid="sub-trace" /> }));
vi.mock('../MemoryOverview', () => ({ default: () => <div data-testid="sub-overview" /> }));
vi.mock('../KnowledgeView', () => ({ default: () => <div data-testid="sub-knowledge" /> }));
vi.mock('../PlansView', () => ({ default: () => <div data-testid="sub-plans" /> }));
vi.mock('../SessionsView', () => ({ default: () => <div data-testid="sub-sessions" /> }));
vi.mock('../MemorySearch', () => ({ default: () => <div data-testid="sub-search" /> }));
vi.mock('../GraphView', () => ({ default: () => <div data-testid="sub-graph" /> }));
vi.mock('../SharedMemoryTab', () => ({ default: () => <div data-testid="sub-shared" /> }));
vi.mock('../IndexView', () => ({ default: () => <div data-testid="sub-index" /> }));

/** A ResizeObserver the test drives: jsdom never lays anything out, so the
 *  panel's own collapse behaviour is otherwise unobservable. */
class ControllableRO {
  static instances: ControllableRO[] = [];
  readonly callback: (entries: unknown[]) => void;
  readonly observed: Element[] = [];
  constructor(callback: (entries: unknown[]) => void) {
    this.callback = callback;
    ControllableRO.instances.push(this);
  }
  observe(el: Element) { this.observed.push(el); }
  unobserve() {}
  disconnect() {}
  fire(width: number, height: number): void {
    this.callback([{ target: this.observed[0], contentRect: { width, height, top: 0, left: 0 } }]);
  }
}

import MemoryPanel from '../MemoryPanel';

/** The panel's own header: the strip that carries the title and the indexing
 *  chip, and the only place the promote / restore control is rendered. It is
 *  the root's first child by construction - root, header, body - so this reads
 *  the structure rather than a test id the panel does not need. */
function header(): HTMLElement {
  const root = document.body.firstElementChild?.firstElementChild as HTMLElement | null;
  const el = root?.firstElementChild as HTMLElement | null;
  if (!el) throw new Error('the memory panel header is not mounted');
  return el;
}

function control(): HTMLElement {
  const el = header().querySelector<HTMLElement>('button[aria-label]');
  if (!el) throw new Error('the panel header has no control');
  return el;
}

/** The navigation rail the panel collapses to icons. It is the only focusable
 *  element in the panel, which is also what makes it reachable by keyboard. */
function navRail(): HTMLElement {
  const el = header().nextElementSibling?.firstElementChild as HTMLElement | null;
  if (!el) throw new Error('the panel has no navigation rail');
  return el;
}

beforeEach(() => {
  h.openViewTab.length = 0;
  ControllableRO.instances = [];
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = ControllableRO;
});

/** Mount, then let the panel's overview fetch land. The panel reads it on
 *  mount and re-renders when it arrives, so a test that asserted straight after
 *  `render` would be racing that update. */
async function renderPanel(ui: ReactElement) {
  const out = render(ui);
  await act(async () => { await Promise.resolve(); });
  return out;
}

afterEach(() => {
  cleanup();
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});

describe('in the side rail', () => {
  it('offers a maximize control in the panel header, and it opens the view tab', async () => {
    await renderPanel(<MemoryPanel placement="rail" />);
    const button = control();
    // A sentence, per the style guide's human-language rule.
    expect(button.getAttribute('aria-label')).toMatch(/open memory in the editor area/i);
    expect(button.getAttribute('title')).toMatch(/open memory in the editor area/i);

    fireEvent.click(button);

    // The existing action, not a second mechanism: the store builds the
    // `view:memory` tab and focuses it in the active pane.
    expect(h.openViewTab).toEqual([{ id: 'memory', name: 'Memory' }]);
  });

  it('defaults to the rail placement, so an unmounted caller still promotes', async () => {
    await renderPanel(<MemoryPanel />);
    fireEvent.click(control());
    expect(h.openViewTab).toEqual([{ id: 'memory', name: 'Memory' }]);
  });
});

describe('in the centre', () => {
  it('offers restore instead, and restoring is the tab\'s close', async () => {
    const onDemote = vi.fn();
    await renderPanel(<MemoryPanel placement="center" onDemote={onDemote} />);
    const button = control();
    expect(button.getAttribute('aria-label')).toMatch(/move memory back to the side panel/i);
    expect(button).not.toBeDisabled();

    fireEvent.click(button);

    expect(onDemote).toHaveBeenCalledTimes(1);
    // Restoring is not a second tab-management path: it must never open one.
    expect(h.openViewTab).toEqual([]);
  });

  it('disables the control when the host gave it nothing to restore to', async () => {
    await renderPanel(<MemoryPanel placement="center" />);
    const button = control();
    expect(button).toBeDisabled();
    fireEvent.click(button);
  });
});

describe('layout-agnostic', () => {
  it('takes its width from the host rather than declaring one', async () => {
    // Rendered in a ~420px rail and across the whole stage: a level that sizes
    // itself from its content stretches the pane it is in, and a `width: 420`
    // here would pin the centre view to the rail's width.
    const { container } = await renderPanel(<MemoryPanel placement="rail" />);
    const root = container.firstElementChild as HTMLElement;
    expect(root.style.width).toBe('100%');
    expect(root.style.minWidth).toBe('0px');
    expect(root.style.overflow).toBe('hidden');
  });

  it('collapses its navigation rail when the host is too narrow for labels', async () => {
    await renderPanel(<MemoryPanel placement="rail" />);
    const observer = ControllableRO.instances[ControllableRO.instances.length - 1];
    expect(observer, 'the panel must observe its own width').toBeDefined();

    act(() => { observer?.fire(1180, 800); });
    expect(navRail().style.width).toBe('220px');

    // A dragged sidebar, or a split pane holding the promoted panel.
    act(() => { observer?.fire(330, 800); });
    expect(navRail().style.width).toBe('44px');

    act(() => { observer?.fire(900, 800); });
    expect(navRail().style.width).toBe('220px');
  });
});
