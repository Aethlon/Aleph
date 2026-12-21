/**
 * The view-tab registry and its host.
 *
 * A `view:<id>` tab is a panel in the workbench, and this suite pins the three
 * things that make that generic rather than special-cased:
 *
 *  1. RESOLUTION. The ids the shell already used (`agents`, `lsp-errors`) still
 *     resolve, and the memory panel is a third entry in the same table rather
 *     than a branch in the shell. `AppShell` used to name those two ids in two
 *     `if` statements; this file is why it does not have to name any.
 *  2. THE FALLBACK. An id with nothing registered renders a named card with one
 *     action - never a blank pane, which is indistinguishable from a hung app.
 *  3. THE MEASURED BOX. Every panel is handed its host's content-box size, and
 *     updates when it changes. The same memory panel is rendered in a ~420px
 *     side rail and across the whole stage, and neither a split nor a sidebar
 *     drag fires `window.resize` - so a panel that paints a canvas has to be
 *     told, and this is the seam the graph owner picks up.
 *
 * The panels themselves are doubled: the registry's job is the LOOKUP, and
 * mounting the agents console or the memory view tree would test somebody
 * else's component instead.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup, act } from '@testing-library/react';

// -- Panel doubles ----------------------------------------------------------
// Hoisted because a `vi.mock` factory runs before this module body.
const h = vi.hoisted(() => ({
  /** Every context a registered view was rendered with, newest last. */
  contexts: [] as { id: string; width: number; height: number; placement: string; onClose: unknown; name: string; path: string }[],
  /** Props the memory panel was mounted with. */
  memoryProps: [] as { placement?: string; onDemote?: unknown }[],
  agentClose: [] as unknown[],
}));

vi.mock('../../agents/AgentPanel', () => ({
  default: ({ onClose }: { onClose: () => void }) => {
    h.agentClose.push(onClose);
    return <div data-testid="agents-panel" />;
  },
}));
vi.mock('../../lsp/LspErrorPanel', () => ({
  default: () => <div data-testid="lsp-error-panel" />,
}));
vi.mock('../../../features/memory/MemoryPanel', () => ({
  default: (props: { placement?: string; onDemote?: unknown }) => {
    h.memoryProps.push(props);
    return <div data-testid="memory-panel" />;
  },
}));
vi.mock('../../lsp/HierarchyPanel', () => ({
  default: () => <div data-testid="hierarchy-panel" />,
}));

/**
 * A ResizeObserver the test drives by hand. jsdom never lays anything out, so
 * without this the host could only ever report 0x0 and the "the panel is told
 * its size" property would be untestable.
 */
class ControllableRO {
  static last: ControllableRO | null = null;
  readonly callback: (entries: unknown[]) => void;
  readonly observed: Element[] = [];
  constructor(callback: (entries: unknown[]) => void) {
    this.callback = callback;
    ControllableRO.last = this;
  }
  observe(el: Element) { this.observed.push(el); }
  unobserve() {}
  disconnect() {}
  fire(width: number, height: number): void {
    this.callback([{ target: this.observed[0], contentRect: { width, height, top: 0, left: 0 } }]);
  }
}

import {
  _resetViewTabRegistry,
  getViewTab,
  hasViewTab,
  isViewTabPath,
  registerViewTab,
  viewTabId,
  viewTabIds,
  viewTabPath,
  type ViewTabContext,
} from '../registry';
import { BUILT_IN_VIEW_TABS, registerBuiltInViewTabs } from '../builtinViews';
import ViewTabHost from '../ViewTabHost';
import appShellSrc from '../../../layouts/AppShell.tsx?raw';

beforeEach(() => {
  _resetViewTabRegistry();
  registerBuiltInViewTabs();
  h.contexts.length = 0;
  h.memoryProps.length = 0;
  h.agentClose.length = 0;
  ControllableRO.last = null;
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = ControllableRO;
});

afterEach(() => {
  cleanup();
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
});

/** A view that records the context it was handed, for the measured-box test. */
function registerProbe(id = 'probe'): void {
  registerViewTab({
    id,
    name: 'Probe',
    render: (ctx: ViewTabContext) => {
      h.contexts.push(ctx);
      return <div data-testid="probe-panel" />;
    },
  });
}

describe('resolution', () => {
  it('resolves the two ids the shell used to hard-code', () => {
    // `view:agents` and `view:lsp-errors` were two `if` statements in
    // AppShell, mounted as an overlay over the stage. They are table entries.
    expect(getViewTab('view:agents')?.name).toBe('Crew');
    expect(getViewTab('view:lsp-errors')?.name).toBe('Language servers');
    expect(hasViewTab('view:agents')).toBe(true);
    expect(hasViewTab('view:lsp-errors')).toBe(true);
  });

  it('registers the whole memory panel as a view, not one of its sub-views', () => {
    // Every memory sub-tab (Index, Knowledge, Sessions, the graph) is a long
    // table or a wide canvas, so the view is the panel itself and the panel
    // keeps its own sub-navigation.
    expect(getViewTab('view:memory')?.name).toBe('Memory');
    // `viewTabIds()` sorts; the built-in list is in registration order. Both are
    // pinned because a view added twice under two spellings would show up in
    // exactly one of them.
    expect(viewTabIds()).toEqual([
      'agents', 'bookmarks', 'database', 'devops', 'docker', 'hierarchy', 'lsp-errors', 'memory', 'monitoring', 'testing', 'todos',
    ]);
    expect(BUILT_IN_VIEW_TABS.map((d) => d.id)).toEqual([
      'agents', 'lsp-errors', 'memory', 'hierarchy', 'todos', 'monitoring', 'docker', 'testing', 'bookmarks', 'database', 'devops',
    ]);
  });

  it('registers the hierarchy as a centre tab, not a sidebar panel', () => {
    // The outline answers "what is in this file", so it fits the rail. A
    // hierarchy's rows are positions in OTHER files, so its main verb is
    // navigating away - which is why it is a `view:` tab and why the shell still
    // names no panel at all.
    expect(getViewTab('view:hierarchy')?.name).toBe('Hierarchy');
    expect(getViewTab('hierarchy')?.id).toBe('hierarchy');
  });

  it('accepts a bare id, a tab path, and an id that is already prefixed', () => {
    // `openViewTab(id, name)` builds `view:${id}`, so a caller that passes
    // `view:lsp-errors` opens `view:view:lsp-errors` - a shape that occurs in
    // this codebase. Every prefix is stripped rather than only the first, so
    // such a call lands on the same panel instead of the fallback.
    for (const id of ['agents', 'view:agents', 'view:view:agents', '  view:agents  ']) {
      expect(viewTabId(id)).toBe('agents');
      expect(getViewTab(id)?.name).toBe('Crew');
    }
    expect(viewTabPath('view:memory')).toBe('view:memory');
    expect(viewTabPath('memory')).toBe('view:memory');
    expect(isViewTabPath('view:agents')).toBe(true);
    expect(isViewTabPath('C:/p/src/app.ts')).toBe(false);
  });

  it('replaces a registration instead of keeping both, and can be emptied', () => {
    registerViewTab({ id: 'probe', name: 'first', render: () => <div /> });
    registerViewTab({ id: 'probe', name: 'second', render: () => <div /> });
    expect(getViewTab('view:probe')?.name).toBe('second');
    expect(viewTabIds().filter((id) => id === 'probe')).toHaveLength(1);

    _resetViewTabRegistry();
    expect(getViewTab('view:agents')).toBeUndefined();
    expect(viewTabIds()).toEqual([]);
  });

  it('is wired by the shell, which is the only surface that owns the panels', () => {
    // The viewer resolves ids but imports no panel, so a `view:` tab rendered by
    // a host that forgot to register would fall back. The shell is what
    // registers, and this pins it.
    expect(appShellSrc).toMatch(/from '\.\.\/components\/viewTabs\/builtinViews'/);
    expect(appShellSrc).toMatch(/registerBuiltInViewTabs\(\)/);
  });
});

describe('the host', () => {
  it('renders the registered panel for the tab in front of it', () => {
    render(<ViewTabHost path="view:agents" onClose={() => {}} />);
    expect(screen.getByTestId('agents-panel')).toBeInTheDocument();
    expect(document.querySelector('[data-view-id="agents"]')).not.toBeNull();

    cleanup();
    render(<ViewTabHost path="view:lsp-errors" onClose={() => {}} />);
    expect(screen.getByTestId('lsp-error-panel')).toBeInTheDocument();

    cleanup();
    render(<ViewTabHost path="view:hierarchy" onClose={() => {}} />);
    expect(screen.getByTestId('hierarchy-panel')).toBeInTheDocument();
    // Resolved through the same code path as the other two - not a branch.
    expect(document.querySelector('[data-view-id="hierarchy"]')).not.toBeNull();
  });

  it('hands the memory panel the centre placement and the tab\'s close as its restore action', () => {
    const onClose = vi.fn();
    render(<ViewTabHost path="view:memory" onClose={onClose} />);
    expect(screen.getByTestId('memory-panel')).toBeInTheDocument();
    expect(h.memoryProps).toHaveLength(1);
    expect(h.memoryProps[0].placement).toBe('center');
    // Restoring out of the centre IS the tab's close: the workbench goes back to
    // whatever was on screen and the rail item is where the panel lives again.
    expect(h.memoryProps[0].onDemote).toBe(onClose);
    expect(h.memoryProps[0].onDemote).toBeTypeOf('function');
  });

  it('gives the agents console the same close action it had in the shell', () => {
    const onClose = vi.fn();
    render(<ViewTabHost path="view:agents" onClose={onClose} />);
    expect(h.agentClose[0]).toBe(onClose);
  });

  it('names an unregistered view instead of rendering a blank pane', () => {
    render(<ViewTabHost path="view:no-such-panel" onClose={() => {}} />);
    const fallback = screen.getByTestId('view-tab-unknown');
    expect(fallback).toBeInTheDocument();
    expect(fallback.textContent).toContain('no-such-panel');
    expect(fallback.textContent).toMatch(/not available/i);
  });

  it('closes the tab from the fallback, so an unknown view is not a dead end', () => {
    const onClose = vi.fn();
    render(<ViewTabHost path="view:nope" onClose={onClose} />);
    fireEvent.click(screen.getByRole('button', { name: /close this tab/i }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('is a fluid box: it takes its width from the pane and never a fixed one', () => {
    // Same width contract as the editor host above it. A view tab is mounted in
    // a pane that the user splits, drags and collapses; one level that sizes
    // itself strands whatever the panel painted inside it.
    render(<ViewTabHost path="view:agents" onClose={() => {}} />);
    const host = screen.getByTestId('view-tab-host');
    expect(host.style.width).toBe('100%');
    expect(host.style.minWidth).toBe('0px');
    expect(host.style.height).toBe('100%');
    expect(host.style.display).toBe('flex');
    expect(host.style.maxWidth).toBe('');
  });
});

describe('the measured box', () => {
  it('reports the host size to the panel and re-reports it on every change', () => {
    registerProbe();
    render(<ViewTabHost path="view:probe" onClose={() => {}} />);
    const observer = ControllableRO.last;
    expect(observer, 'the host must observe itself').not.toBeNull();
    expect(observer?.observed).toHaveLength(1);

    // jsdom reports a 0x0 rect at mount, which is the "before the first
    // observation" value a panel sees on its first render.
    expect(h.contexts[h.contexts.length - 1]?.width).toBe(0);

    act(() => { observer?.fire(420, 900); });
    expect(h.contexts[h.contexts.length - 1]?.width).toBe(420);
    expect(h.contexts[h.contexts.length - 1]?.height).toBe(900);

    // The same panel is promoted to the centre and the stage is 1180px wide.
    // Nothing about that fires `window.resize`, so this is the only signal a
    // canvas has.
    act(() => { observer?.fire(1180, 760); });
    expect(h.contexts[h.contexts.length - 1]?.width).toBe(1180);

    const host = screen.getByTestId('view-tab-host');
    expect(host.getAttribute('data-view-width')).toBe('1180');
  });

  it('passes the tab path, id and label through with the size', () => {
    registerProbe();
    render(<ViewTabHost path="view:probe" name="Probe tab" onClose={() => {}} />);
    const ctx = h.contexts[h.contexts.length - 1]!;
    expect(ctx.path).toBe('view:probe');
    expect(ctx.id).toBe('probe');
    expect(ctx.name).toBe('Probe tab');
    expect(ctx.placement).toBe('center');
  });

  it('falls back to the registry name when the tab has none of its own', () => {
    registerProbe();
    render(<ViewTabHost path="view:probe" onClose={() => {}} />);
    expect(h.contexts[h.contexts.length - 1]?.name).toBe('Probe');
  });

  it('stops observing when the tab goes away', () => {
    registerProbe();
    const { unmount } = render(<ViewTabHost path="view:probe" onClose={() => {}} />);
    const observer = ControllableRO.last!;
    const disconnect = vi.spyOn(observer, 'disconnect');
    unmount();
    expect(disconnect).toHaveBeenCalled();
  });
});
