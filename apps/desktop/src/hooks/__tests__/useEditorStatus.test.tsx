/**
 * The shared editor-status selector - the one derivation behind the footer and
 * behind the editor pane's caret.
 *
 * Before this existed the same four facts were computed twice: `SlidePanelViewer`
 * derived them inline for a status strip under EVERY editor pane, and the app
 * footer knew nothing about the editor. These tests pin the properties that make
 * it safe to have ONE answer:
 *
 *  1. IT NAMES THE FOCUSED PANE. With a split editor, the footer describes the
 *     pane that has focus - the one Ctrl+W and Ctrl+Tab act on - and not the
 *     leftmost one and not the store's last-opened tab.
 *  2. IT SAYS NOTHING WHEN THERE IS NOTHING TO SAY. No tabs, a pane whose active
 *     tab was reconciled away, a `view:` panel: no path, no language, no caret,
 *     no server state. Every consumer renders from these fields, so a phantom
 *     value here becomes chrome that describes a file nobody is looking at.
 *  3. A CARET BELONGS TO A (pane, path) PAIR. A background pane's editor reports
 *     positions too, and a position left behind by the file you just left must
 *     not be shown under the file you are on now.
 *
 * The app store is a plain double (`editorHostWidth.test.tsx` does the same): the
 * hook reads it through selectors, so a test mutates the state and re-renders.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { renderHook, act, cleanup } from '@testing-library/react';

type Tab = { path: string; name: string; kind: string; content?: string };
type Pane = { id: string; tabs: string[]; active: string | null };
type State = {
  slidePanelTabs: Tab[];
  slidePanelActiveTab: string | null;
  slidePanes: Pane[];
  focusedPaneId: string;
  dirtyFiles: string[];
};

const h = vi.hoisted(() => ({
  state: {
    slidePanelTabs: [] as Tab[],
    slidePanelActiveTab: null as string | null,
    slidePanes: [{ id: 'main', tabs: [] as string[], active: null as string | null }],
    focusedPaneId: 'main',
    dirtyFiles: [] as string[],
  } as State,
  project: null as { path: string } | null,
  serverStatuses: new Map<string, Record<string, unknown>>(),
}));

vi.mock('../../store', () => {
  const useStore = Object.assign(
    (selector?: (s: State) => unknown) => (selector ? selector(h.state) : h.state),
    { getState: () => h.state, subscribe: () => () => {} },
  );
  return { useStore };
});
vi.mock('../../store/haruStore', () => ({
  useHaruStore: (selector: (s: { currentProject: { path: string } | null }) => unknown) =>
    selector({ currentProject: h.project }),
}));
vi.mock('../../lib/lsp/lspStore', () => ({
  useLspStore: (selector: (s: { serverStatuses: Map<string, unknown> }) => unknown) =>
    selector({ serverStatuses: h.serverStatuses }),
}));
// The real `monacoSetup` pulls monaco in; the hook only wants the extension.
vi.mock('../../lib/editor/monacoSetup', () => ({
  extForName: (name: string) => (/\.([A-Za-z0-9]+)$/.exec(name)?.[1] ?? '').toLowerCase(),
}));

import { useEditorStatus, _resetEditorCursor } from '../useEditorStatus';

const A = 'C:/p/src/a.ts';
const B = 'C:/p/src/b.rs';
const AGENTS = 'view:agents';
const MAKEFILE = 'C:/p/Makefile';

/** Two panes, each with one file; focus is the parameter. */
function twoPanes(focusedPaneId = 'main') {
  setState({
    slidePanelTabs: [
      { path: A, name: 'a.ts', kind: 'text', content: 'a' },
      { path: B, name: 'b.rs', kind: 'text', content: 'b' },
    ],
    slidePanelActiveTab: focusedPaneId === 'main' ? A : B,
    slidePanes: [
      { id: 'main', tabs: [A], active: A },
      { id: 'right', tabs: [B], active: B },
    ],
    focusedPaneId,
  });
}

/** One pane holding one file. */
function oneFile(path = A, name = 'a.ts') {
  setState({
    slidePanelTabs: [{ path, name, kind: 'text', content: 'x' }],
    slidePanelActiveTab: path,
    slidePanes: [{ id: 'main', tabs: [path], active: path }],
    focusedPaneId: 'main',
  });
}

function setState(next: Partial<State>) {
  Object.assign(h.state, next);
}

beforeEach(() => {
  h.project = { path: 'C:/p' };
  h.serverStatuses = new Map();
  _resetEditorCursor();
  setState({
    slidePanelTabs: [],
    slidePanelActiveTab: null,
    slidePanes: [{ id: 'main', tabs: [], active: null }],
    focusedPaneId: 'main',
    dirtyFiles: [],
  });
});

afterEach(() => cleanup());

describe('the focused pane is the one it describes', () => {
  it('derives path, name, language and label from the focused pane', () => {
    twoPanes('main');
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.tabId).toBe(A);
    expect(result.current.path).toBe(A);
    expect(result.current.name).toBe('a.ts');
    expect(result.current.kind).toBe('text');
    expect(result.current.language?.label).toBe('TypeScript');
    expect(result.current.displayName).toBe('src/a.ts');
    expect(result.current.isDirty).toBe(false);
  });

  it('follows focus to the right-hand pane, not the store’s last-opened tab', () => {
    twoPanes('main');
    // `setFocusedPane` moves the global active with the focus, so both move
    // together - or the footer names the pane behind the caret.
    setState({ focusedPaneId: 'right', slidePanelActiveTab: B });
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.tabId).toBe(B);
    expect(result.current.path).toBe(B);
    expect(result.current.language?.label).toBe('Rust');
  });

  it('still describes something when the focused pane id is stale', () => {
    twoPanes('main');
    setState({ focusedPaneId: 'pane-that-was-closed', slidePanelActiveTab: B });
    const { result } = renderHook(() => useEditorStatus());
    // The reconciler always leaves at least one pane, so there is always
    // something to describe; a stale focus must not blank the footer.
    expect(result.current.path).not.toBeNull();
  });

  it('marks the focused file dirty and nothing else', () => {
    twoPanes('main');
    setState({ dirtyFiles: [B] });
    const { result, rerender } = renderHook(() => useEditorStatus());
    expect(result.current.path).toBe(A);
    expect(result.current.isDirty).toBe(false);

    setState({ focusedPaneId: 'right', slidePanelActiveTab: B });
    rerender();
    expect(result.current.path).toBe(B);
    expect(result.current.isDirty).toBe(true);
  });

  it('does not describe a tab from another project', () => {
    h.project = { path: 'C:/other' };
    oneFile();
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.visibleTabs).toHaveLength(0);
    expect(result.current.path).toBeNull();
    expect(result.current.language).toBeNull();
  });
});

describe('nothing to describe means nothing said', () => {
  it('is empty when no tab is open', () => {
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.tabId).toBeNull();
    expect(result.current.path).toBeNull();
    expect(result.current.name).toBe('');
    expect(result.current.kind).toBe('');
    expect(result.current.displayName).toBe('');
    expect(result.current.language).toBeNull();
    expect(result.current.isDirty).toBe(false);
    expect(result.current.cursor).toBeNull();
    expect(result.current.lspStatuses).toEqual([]);
    expect(result.current.isViewTab).toBe(false);
  });

  it('is empty when the pane holds tabs but has no active one', () => {
    setState({
      slidePanelTabs: [{ path: A, name: 'a.ts', kind: 'text' }],
      slidePanelActiveTab: null,
      slidePanes: [{ id: 'main', tabs: [A], active: null }],
      focusedPaneId: 'main',
    });
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.path).toBeNull();
    expect(result.current.language).toBeNull();
  });

  it('treats a view tab as a panel: named, but not a file', () => {
    setState({
      slidePanelTabs: [{ path: AGENTS, name: 'Agents', kind: 'view' }],
      slidePanelActiveTab: AGENTS,
      slidePanes: [{ id: 'main', tabs: [AGENTS], active: AGENTS }],
      focusedPaneId: 'main',
    });
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.isViewTab).toBe(true);
    expect(result.current.tabId).toBe(AGENTS);
    expect(result.current.path).toBeNull();
    expect(result.current.displayName).toBe('');
    expect(result.current.language).toBeNull();
    expect(result.current.lspStatuses).toEqual([]);
  });

  it('reports no server for a language that has none registered', () => {
    oneFile();
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.language?.label).toBe('TypeScript');
    // Empty is what lets the footer render no server chip at all: a permanently
    // greyed circle is not a status, it is noise.
    expect(result.current.lspStatuses).toEqual([]);
  });

  it('reports only this file’s language server', () => {
    h.serverStatuses = new Map([
      ['ts', { serverId: 'ts', languageId: 'typescript', extension: 'ts', running: true, status: 'running' }],
      ['py', { serverId: 'py', languageId: 'python', extension: 'py', running: true, status: 'running' }],
    ]);
    oneFile();
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.lspStatuses).toHaveLength(1);
    expect(result.current.lspStatuses[0].languageId).toBe('typescript');
  });
});

describe('a caret belongs to the pane and the file it was typed in', () => {
  it('shows what the focused pane reported, and nothing before that', () => {
    twoPanes('main');
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.cursor).toBeNull();

    act(() => result.current.reportCursor('main', A, { line: 12, column: 4 }));
    expect(result.current.cursor).toEqual({ line: 12, column: 4 });
  });

  it('ignores a report from a pane that is not focused', () => {
    twoPanes('main');
    const { result } = renderHook(() => useEditorStatus());
    act(() => result.current.reportCursor('right', B, { line: 900, column: 1 }));
    expect(result.current.cursor).toBeNull();
  });

  it('drops a caret whose file is no longer the active one', () => {
    twoPanes('main');
    const { result, rerender } = renderHook(() => useEditorStatus());
    act(() => result.current.reportCursor('main', A, { line: 12, column: 4 }));
    expect(result.current.cursor).not.toBeNull();

    // Move to b.rs without a new position: the old line number belongs to a
    // file that is no longer on screen, so the footer says nothing rather than
    // "Ln 12" under a Rust file.
    setState({ focusedPaneId: 'right', slidePanelActiveTab: B });
    rerender();
    expect(result.current.path).toBe(B);
    expect(result.current.cursor).toBeNull();
  });

  it('keeps the last real position when the editor reports no caret', () => {
    twoPanes('main');
    const { result } = renderHook(() => useEditorStatus());
    act(() => result.current.reportCursor('main', A, { line: 7, column: 2 }));
    // The editor reports null when its surface tears down. The position is
    // still true of this file, so it stays; the guard is the (pane, path) pair,
    // not the report.
    act(() => result.current.reportCursor('main', A, null));
    expect(result.current.cursor).toEqual({ line: 7, column: 2 });
  });
});

describe('the shared naming helpers', () => {
  it('names an unknown extension after itself rather than leaving it blank', () => {
    oneFile(MAKEFILE, 'Makefile');
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.language?.label).toBe('TEXT');
    expect(result.current.displayName).toBe('Makefile');
  });

  it('falls back to the bare file name outside a project', () => {
    h.project = null;
    oneFile();
    const { result } = renderHook(() => useEditorStatus());
    expect(result.current.displayName).toBe('a.ts');
  });
});
