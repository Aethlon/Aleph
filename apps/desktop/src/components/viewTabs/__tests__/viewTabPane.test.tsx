/**
 * A `view:` tab is an ordinary workbench tab.
 *
 * `openViewTab` already wrote a `slidePanelTabs` entry of kind `view`, so the tab
 * strip, the pane layout, splits, drag-between-panes, `Ctrl+W` and `Ctrl+Tab`
 * treated it as a tab from the start. What was missing was a BODY: the panel was
 * mounted by the shell, in an absolute overlay, for two ids. This suite renders
 * the real `SlidePanelViewer` over a store double with real pane semantics and
 * pins the properties that make the view path indistinguishable from a file
 * path - except that it renders a panel and contributes nothing to the footer.
 *
 * The panels are doubled; the registry, the host and the viewer are not.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, fireEvent, cleanup, act } from '@testing-library/react';
import { createStore } from 'zustand/vanilla';

type Tab = { path: string; name: string; kind: string; content?: string };
type Pane = { id: string; tabs: string[]; active: string | null };

type State = {
  slidePanelTabs: Tab[];
  slidePanelActiveTab: string | null;
  slidePanelOpen: boolean;
  slidePanes: Pane[];
  focusedPaneId: string;
  dirtyFiles: string[];
  currentDir: string;
  openViewTab: (id: string, name: string) => void;
  closeSlidePanelTab: (path: string) => void;
  setActiveInPane: (paneId: string, path: string) => void;
  setFocusedPane: (paneId: string) => void;
  moveTabBetweenPanes: (path: string, toPaneId: string, index?: number) => void;
  addNotification: () => void;
};

const h = vi.hoisted(() => ({
  /** Paths the viewer asked the store to close. */
  closed: [] as string[],
  /** The unsaved-changes dialog is the thing a view tab must never trigger. */
  unsavedPromptRenders: 0,
}));

const A = 'C:/p/src/a.ts';
const TEXT_A = 'export const a = 1;';

/**
 * The store, with the pane semantics the real slice has. They are reproduced
 * rather than stubbed because every assertion below is about state the user can
 * see: a view tab has to open, focus, cycle and close exactly like a file, and
 * a `vi.fn()` that records the call would assert nothing about that.
 */
const store = createStore<State>((set) => ({
  slidePanelTabs: [],
  slidePanelActiveTab: null,
  slidePanelOpen: true,
  slidePanes: [{ id: 'main', tabs: [], active: null }],
  focusedPaneId: 'main',
  dirtyFiles: [],
  currentDir: 'C:/p',

  openViewTab: (id, name) => {
    const path = `view:${id}`;
    set((s) => {
      const tabs = s.slidePanelTabs.some((t) => t.path === path)
        ? s.slidePanelTabs
        : [...s.slidePanelTabs, { path, name, kind: 'view' }];
      const panes = s.slidePanes.length > 0 ? s.slidePanes : [{ id: 'main', tabs: [], active: null }];
      const owner = panes.some((p) => p.id === s.focusedPaneId) ? s.focusedPaneId : panes[0].id;
      return {
        slidePanelOpen: true,
        slidePanelTabs: tabs,
        slidePanes: panes.map((p) => (p.id === owner ? { ...p, tabs: [...p.tabs.filter((t) => t !== path), path], active: path } : p)),
        focusedPaneId: owner,
        slidePanelActiveTab: path,
      };
    });
  },

  closeSlidePanelTab: (path) => {
    h.closed.push(path);
    set((s) => {
      let panes = s.slidePanes.map((p) => {
        if (!p.tabs.includes(path)) return p;
        const idx = p.tabs.indexOf(path);
        const tabs = p.tabs.filter((t) => t !== path);
        return { ...p, tabs, active: p.active === path ? (tabs[Math.min(idx, tabs.length - 1)] ?? null) : p.active };
      });
      panes = panes.filter((p) => p.tabs.length > 0);
      if (panes.length === 0) panes = [{ id: 'main', tabs: [], active: null }];
      const focusedPaneId = panes.some((p) => p.id === s.focusedPaneId) ? s.focusedPaneId : panes[panes.length - 1].id;
      return {
        slidePanelTabs: s.slidePanelTabs.filter((t) => t.path !== path),
        slidePanes: panes,
        focusedPaneId,
        slidePanelActiveTab: panes.find((p) => p.id === focusedPaneId)?.active ?? null,
      };
    });
  },

  setActiveInPane: (paneId, path) => {
    set((s) => {
      if (!s.slidePanes.some((p) => p.id === paneId && p.tabs.includes(path))) return s;
      return {
        slidePanes: s.slidePanes.map((p) => (p.id === paneId ? { ...p, active: path } : p)),
        slidePanelActiveTab: paneId === s.focusedPaneId ? path : s.slidePanelActiveTab,
      };
    });
  },

  setFocusedPane: (paneId) => {
    set((s) => (s.slidePanes.some((p) => p.id === paneId) ? { focusedPaneId: paneId } : s));
  },

  moveTabBetweenPanes: (path, toPaneId) => {
    set((s) => ({
      slidePanes: s.slidePanes.map((p) => (p.id === toPaneId ? { ...p, tabs: [...p.tabs.filter((t) => t !== path), path], active: path } : { ...p, tabs: p.tabs.filter((t) => t !== path) })),
      slidePanelActiveTab: path,
    }));
  },

  addNotification: () => {},
}));

vi.mock('../../../store', async () => {
  const { useSyncExternalStore } = await import('react');
  const useStore = Object.assign(
    (selector?: (s: State) => unknown) => {
      const s = useSyncExternalStore(store.subscribe, () => store.getState(), () => store.getState());
      return selector ? selector(s) : s;
    },
    {
      getState: () => store.getState(),
      subscribe: (l: (s: State, p: State) => void) => store.subscribe(l),
      setState: (p: Partial<State>) => store.setState(p),
    },
  );
  return { useStore, useEditorTabStore: () => ({ editorTabs: {} }) };
});
vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: unknown) => unknown) => selector({ currentProject: { path: 'C:/p' } }),
}));
// The double honours the selector: `useEditorStatus` reads `serverStatuses`
// through a plain selector, and a double that drops it hands the hook the whole
// store where a Map belongs.
vi.mock('../../../lib/lsp/lspStore', () => {
  const state = { diagnostics: new Map(), getDiagnostics: () => [], serverStatuses: new Map() };
  return {
    useLspStore: Object.assign(
      (selector?: (s: typeof state) => unknown) => (selector ? selector(state) : state),
      { getState: () => state, subscribe: () => () => {} },
    ),
  };
});
vi.mock('../../../lib/editor/monacoSetup', () => ({
  extForName: (name: string) => (name.split('.').pop() ?? '').toLowerCase(),
}));
vi.mock('../../../lib/api/files', () => ({ sandboxRoot: () => 'C:/p' }));
vi.mock('../../editor/EditorErrorBoundary', () => ({
  default: ({ children }: { children: unknown }) => children,
}));
// A view tab has no buffer, so this dialog must never be reached for one. It
// counts its renders rather than returning null silently, so "the view path
// skips the unsaved guard" is an assertion and not an absence.
vi.mock('../../UnsavedWorkDialog', () => ({
  UnsavedFileConfirm: () => {
    h.unsavedPromptRenders += 1;
    return <div data-testid="unsaved-confirm" />;
  },
}));
vi.mock('../../editor/MonacoEditor', () => ({
  default: ({ path }: { path: string }) => <div data-testid={`editor-host:${path}`} />,
  disposeMonacoForPath: () => {},
}));
vi.mock('../../agents/AgentPanel', () => ({ default: () => <div data-testid="agents-panel" /> }));
vi.mock('../../lsp/LspErrorPanel', () => ({ default: () => <div data-testid="lsp-error-panel" /> }));
vi.mock('../../../features/memory/MemoryPanel', () => ({ default: () => <div data-testid="memory-panel" /> }));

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

import SlidePanelViewer from '../../SlidePanelViewer';
import { registerBuiltInViewTabs } from '../builtinViews';
import { _resetViewTabRegistry } from '../registry';
import { useEditorStatus } from '../../../hooks/useEditorStatus';

registerBuiltInViewTabs();

/** One file tab open, nothing else - the state a view tab is promoted into. */
function seedFileTab() {
  store.setState({
    slidePanelTabs: [{ path: A, name: 'a.ts', kind: 'text', content: TEXT_A }],
    slidePanelActiveTab: A,
    slidePanes: [{ id: 'main', tabs: [A], active: A }],
    focusedPaneId: 'main',
  });
}

function openMemoryTab() {
  act(() => { store.getState().openViewTab('memory', 'Memory'); });
}

function activeTabPath(): string | null {
  const s = store.getState();
  return s.slidePanes.find((p) => p.id === s.focusedPaneId)?.active ?? s.slidePanelActiveTab;
}

function ctrl(key: string, init: KeyboardEventInit = {}, target: HTMLElement = document.body) {
  // Dispatched on an element, not on `window`: the viewer's listeners are on
  // window, but its Ctrl+Tab handler reads `e.target.closest(...)`, and a
  // window-targeted synthetic event has no `closest`.
  fireEvent.keyDown(target, { key, ctrlKey: true, ...init });
}

/** What the footer would render for the focused pane, read from the one
 *  selector both surfaces use. */
function StatusProbe() {
  const s = useEditorStatus();
  return (
    <div
      data-testid="status-probe"
      data-tab={s.tabId ?? ''}
      data-view={String(s.isViewTab)}
      data-path={s.path ?? ''}
      data-language={s.language?.label ?? ''}
      data-lsp={s.lspStatuses.length}
    />
  );
}

beforeEach(() => {
  _resetViewTabRegistry();
  registerBuiltInViewTabs();
  h.closed.length = 0;
  h.unsavedPromptRenders = 0;
  seedFileTab();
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

describe('a view tab renders its panel in the pane that owns it', () => {
  it('mounts the registered panel, and no editor, when the view tab is active', () => {
    openMemoryTab();
    render(<SlidePanelViewer />);

    expect(screen.getByTestId('memory-panel')).toBeInTheDocument();
    const host = document.querySelector('[data-view-id="memory"]');
    expect(host).not.toBeNull();
    // The editor is not created behind a panel: one pane, one body.
    expect(document.querySelector('[data-testid="editor-host:C:/p/src/a.ts"]')).toBeNull();
  });

  it('keeps the file tab reachable - promoting memory does not close anything', () => {
    openMemoryTab();
    render(<SlidePanelViewer />);
    expect(screen.getByTitle(A)).toBeInTheDocument();
    expect(screen.getByTitle('view:memory')).toBeInTheDocument();

    act(() => { store.getState().setActiveInPane('main', A); });
    expect(screen.getByTestId('editor-host:C:/p/src/a.ts')).toBeInTheDocument();
    expect(document.querySelector('[data-view-id="memory"]')).toBeNull();
  });

  it('treats a restored view tab as a panel even when its kind was lost', () => {
    // The namespace is the truth: a `view:` tab persisted by an older session
    // can come back without its `kind`, and handing `view:<id>` to the binary
    // viewer would be nonsense.
    act(() => {
      store.setState({
        slidePanelTabs: [{ path: 'view:memory', name: 'Memory', kind: '' }],
        slidePanelActiveTab: 'view:memory',
        slidePanes: [{ id: 'main', tabs: ['view:memory'], active: 'view:memory' }],
      });
    });
    render(<SlidePanelViewer />);
    expect(screen.getByTestId('memory-panel')).toBeInTheDocument();
    expect(document.querySelector('[data-view-id="memory"]')).not.toBeNull();
  });

  it('shows a named card for an id nothing is registered under', () => {
    // A tab whose panel has gone away is still a tab; a blank pane would read
    // as a hung app.
    act(() => {
      store.setState({
        slidePanelTabs: [...store.getState().slidePanelTabs, { path: 'view:ghost', name: 'Ghost', kind: 'view' }],
        slidePanelActiveTab: 'view:ghost',
        slidePanes: [{ id: 'main', tabs: [A, 'view:ghost'], active: 'view:ghost' }],
      });
    });
    render(<SlidePanelViewer />);
    expect(screen.getByTestId('view-tab-unknown').textContent).toContain('ghost');
  });
});

describe('focus follows the tab', () => {
  it('activates the view tab when its label is clicked', () => {
    openMemoryTab();
    render(<SlidePanelViewer />);
    act(() => { store.getState().setActiveInPane('main', A); });
    expect(activeTabPath()).toBe(A);

    fireEvent.click(screen.getByTitle('view:memory'));

    expect(activeTabPath()).toBe('view:memory');
    expect(store.getState().slidePanelActiveTab).toBe('view:memory');
    expect(screen.getByTestId('memory-panel')).toBeInTheDocument();
  });

  it('cycles into the view tab with Ctrl+Tab and back out again', () => {
    openMemoryTab();
    act(() => { store.getState().setActiveInPane('main', A); });
    render(<SlidePanelViewer />);

    ctrl('Tab');
    expect(activeTabPath()).toBe('view:memory');
    expect(screen.getByTestId('memory-panel')).toBeInTheDocument();

    ctrl('Tab');
    expect(activeTabPath()).toBe(A);
    expect(screen.getByTestId('editor-host:C:/p/src/a.ts')).toBeInTheDocument();
  });

  it('renders the view tab in the pane that holds it, with the other pane live', () => {
    openMemoryTab();
    act(() => {
      store.getState().moveTabBetweenPanes('view:memory', 'right');
      store.setState({
        slidePanes: [
          { id: 'main', tabs: [A], active: A },
          { id: 'right', tabs: ['view:memory'], active: 'view:memory' },
        ],
        focusedPaneId: 'right',
        slidePanelActiveTab: 'view:memory',
      });
    });
    render(<SlidePanelViewer />);

    const hosts = document.querySelectorAll('[data-view-id="memory"]');
    expect(hosts).toHaveLength(1);
    // Both panes render: the panel in its own, the file still in the other.
    expect(screen.getByTestId('editor-host:C:/p/src/a.ts')).toBeInTheDocument();
    expect(screen.getByTestId('memory-panel')).toBeInTheDocument();
  });
});

describe('Ctrl+W closes a view tab with no unsaved guard', () => {
  it('closes the focused view tab and leaves the file tab on screen', () => {
    openMemoryTab();
    render(<SlidePanelViewer />);
    expect(activeTabPath()).toBe('view:memory');

    ctrl('w');

    // Closed outright: a panel has no buffer, so there is nothing to lose.
    expect(h.closed).toEqual(['view:memory']);
    expect(h.unsavedPromptRenders).toBe(0);
    expect(screen.queryByTestId('memory-panel')).toBeNull();
    expect(activeTabPath()).toBe(A);
    expect(screen.getByTestId('editor-host:C:/p/src/a.ts')).toBeInTheDocument();
  });

  it('closes it from the tab strip\'s close button too', () => {
    openMemoryTab();
    render(<SlidePanelViewer />);

    const tab = screen.getByTitle('view:memory');
    const close = tab.querySelector('button');
    if (!close) throw new Error('the tab strip has no close button');
    fireEvent.click(close);

    expect(h.closed).toEqual(['view:memory']);
    expect(h.unsavedPromptRenders).toBe(0);
  });

  it('leaves Ctrl+Tab alone while a text field has the keyboard', () => {
    // A view tab is a panel and never holds the caret, but the same pane can
    // have a search box focused in it, and cycling tabs under a text field
    // would steal the user's Tab.
    openMemoryTab();
    render(<SlidePanelViewer />);
    act(() => { store.getState().setActiveInPane('main', A); });
    const input = document.createElement('input');
    document.body.appendChild(input);

    ctrl('Tab', {}, input);

    expect(activeTabPath()).toBe(A);
    input.remove();
  });
});

describe('what the footer says about a view tab', () => {
  it('names the tab and nothing else - no path, no language, no server', () => {
    openMemoryTab();
    render(
      <>
        <SlidePanelViewer />
        <StatusProbe />
      </>,
    );
    const probe = screen.getByTestId('status-probe');
    expect(probe.dataset.tab).toBe('view:memory');
    expect(probe.dataset.view).toBe('true');
    // A view tab is a panel: the footer's elements are all conditional on these
    // three, so the status bar renders no editor facts for it.
    expect(probe.dataset.path).toBe('');
    expect(probe.dataset.language).toBe('');
    expect(probe.dataset.lsp).toBe('0');
  });

  it('describes the file again once the view tab is not the active one', () => {
    openMemoryTab();
    render(
      <>
        <SlidePanelViewer />
        <StatusProbe />
      </>,
    );
    act(() => { store.getState().setActiveInPane('main', A); });
    const probe = screen.getByTestId('status-probe');
    expect(probe.dataset.view).toBe('false');
    expect(probe.dataset.path).toBe(A);
    expect(probe.dataset.language).toBe('TypeScript');
  });
});
