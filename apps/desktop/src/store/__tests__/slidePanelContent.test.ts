/**
 * A tab's stored text is the hot-exit copy, so `openSlidePanel` must never
 * replace it with a stale disk read.
 *
 * `openSlidePanel` is the re-open path (explorer click, Ctrl+P, jump-to-file,
 * "Restore this file"). Clicking a tab that is already open now focuses it
 * synchronously; a clean buffer is refreshed from disk in the background and a
 * dirty one is never touched. Overwriting the dirty buffer is invisible in the
 * editor (the model is only seeded once) but it silently rewrites the buffer
 * that the persist layer is about to write - so the wrong text comes back after
 * a restart, and a reload disagrees with what the editor shows.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { create } from 'zustand';
import type { TerminalSlice } from '../types';
import { createTerminalSlice } from '../terminalStore';

const { invokeMock, sandboxRootMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  sandboxRootMock: vi.fn(() => 'C:/p'),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('../../lib/api/files', () => ({ sandboxRoot: sandboxRootMock }));
vi.mock('../../lib/api/sessions', () => ({
  saveSessionMeta: vi.fn(),
  deleteSession: vi.fn(),
  loadPersistedSessions: vi.fn(() => Promise.resolve([])),
}));

const A = 'C:/p/src/a.ts';

type TestState = TerminalSlice & {
  addNotification: (msg: string, kind: string) => void;
  foldertreeExpanded: string[];
  loadDirectoryTree: () => void;
};

/** Only the slice members `openSlidePanel` touches. */
function makeStore() {
  return create<TestState>()((...a) => ({
    ...(createTerminalSlice(...(a as [never, never, never])) as unknown as Record<string, unknown>),
    addNotification: () => {},
    foldertreeExpanded: [],
    loadDirectoryTree: () => {},
  }) as unknown as TestState) as unknown as { getState: () => TestState; setState: (p: unknown) => void };
}

function diskText(text: string) {
  invokeMock.mockImplementation(async (cmd: string) => {
    if (cmd === 'viewer_kind') return { kind: 'text' };
    if (cmd === 'read_file') return text;
    return undefined;
  });
}

function tabContent(store: { getState: () => TestState }, path: string): string | undefined {
  return store.getState().slidePanelTabs.find((t) => t.path === path)?.content;
}

beforeEach(() => {
  invokeMock.mockReset();
  sandboxRootMock.mockReset().mockReturnValue('C:/p');
});

describe('openSlidePanel keeps an already-open tab\'s text', () => {
  it('leaves a DIRTY buffer alone even though disk has older text', async () => {
    const store = makeStore();
    diskText('OLD ON DISK');
    store.setState({
      slidePanelTabs: [{ path: A, name: 'a.ts', kind: 'text', content: 'USER TEXT' }],
      dirtyFiles: [A],
      slidePanes: [{ id: 'main', tabs: [A], active: A }],
    });

    await store.getState().openSlidePanel(A);

    expect(tabContent(store, A)).toBe('USER TEXT');
    expect(store.getState().dirtyFiles).toContain(A);
  });

  it('refreshes a CLEAN tab from disk in the background, without delaying focus', async () => {
    const store = makeStore();
    diskText('OLD ON DISK');
    store.setState({
      slidePanelTabs: [{ path: A, name: 'a.ts', kind: 'text', content: 'PREVIOUS READ' }],
      dirtyFiles: [],
      slidePanes: [{ id: 'main', tabs: [A], active: A }],
    });

    // The click resolves on the buffer already in memory; disk is a follow-up.
    await store.getState().openSlidePanel(A);
    await vi.waitFor(() => expect(tabContent(store, A)).toBe('OLD ON DISK'));
  });

  it('activates an already-open tab without waiting for the viewer/read IPC', async () => {
    const store = makeStore();
    // Both calls hang: the tab is in memory, so neither is on the click path.
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'viewer_kind' || cmd === 'read_file') return new Promise(() => {});
      return Promise.resolve(undefined);
    });
    const B = 'C:/p/src/b.ts';
    store.setState({
      slidePanelTabs: [
        { path: A, name: 'a.ts', kind: 'text', content: 'A' },
        { path: B, name: 'b.ts', kind: 'text', content: 'B' },
      ],
      slidePanes: [{ id: 'main', tabs: [A, B], active: B }],
      focusedPaneId: 'main',
      slidePanelActiveTab: B,
    });

    const opening = store.getState().openSlidePanel(A);
    // The switch is synchronous: it happened before the promise was awaited.
    expect(store.getState().slidePanelActiveTab).toBe(A);
    await opening;
  });

  it('lets the last click win when an older file read resolves later', async () => {
    const store = makeStore();
    const B = 'C:/p/src/b.ts';
    const pending = { releaseA: null as null | (() => void) };
    invokeMock.mockImplementation((cmd: string, args?: { path?: string }) => {
      if (cmd === 'viewer_kind') return Promise.resolve({ kind: 'text' });
      if (cmd === 'read_file') {
        // `openSlidePanel` passes `{ path }`; delay only A.
        return new Promise((resolve) => {
          if (args?.path === A) pending.releaseA = () => resolve('A');
          else resolve('B');
        });
      }
      return Promise.resolve(undefined);
    });

    const openA = store.getState().openSlidePanel(A);
    const openB = store.getState().openSlidePanel(B);
    await openB;
    await vi.waitFor(() => expect(store.getState().slidePanelActiveTab).toBe(B));
    pending.releaseA?.();
    await openA;

    expect(store.getState().slidePanelTabs.map((t) => t.path).sort()).toEqual([A, B].sort());
    expect(store.getState().slidePanelActiveTab).toBe(B);
  });

  it('never demotes an open text tab to a non-text kind', async () => {
    const store = makeStore();
    diskText('still text');
    store.setState({
      slidePanelTabs: [{ path: A, name: 'a.ts', kind: 'text', content: 'x' }],
      slidePanes: [{ id: 'main', tabs: [A], active: A }],
    });

    await store.getState().openSlidePanel(A);

    expect(store.getState().slidePanelTabs[0].kind).toBe('text');
  });
});

describe('Hot exit content and the dirty marker travel together', () => {
  it('a dirty tab is the only one whose text must survive a restart', async () => {
    const store = makeStore();
    diskText('from disk');
    await store.getState().openSlidePanel(A);
    store.setState({ dirtyFiles: [A], slidePanelTabs: store.getState().slidePanelTabs.map((t) => ({ ...t, content: 'unsaved edit' })) });

    // The store's copy is what partialize writes; the guard in the persist layer
    // admits an over-cap buffer precisely when this flag is set.
    expect(tabContent(store, A)).toBe('unsaved edit');
    expect(store.getState().dirtyFiles).toEqual([A]);
  });
});
