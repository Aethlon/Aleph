// Terminal boot restore + close lifecycle.
//
// The contract under test: boot restores AT MOST ONE terminal (the last
// active), prunes dead/stale persisted records instead of resurrecting them,
// the tab list is hard-capped with a clear message, and closing (one, others
// or all) kills the live PTY - its whole process tree via the backend -
// cancels pending session writes and deletes the persisted record.
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { create, type StateCreator } from 'zustand';
import {
  MAX_TERMINAL_TABS,
  closeOtherTerminalTabs,
  createTerminalSlice,
  persistTerminalTabGeometry,
  pruneTerminalTabsForPersist,
  _resetPendingTerminalTabs,
} from '../terminalStore';
import {
  _resetPtyOwners,
  registerTerminalPty,
  terminalPtyForTab,
} from '../../features/terminal/sessionPersistence';
import type { HaruStore } from '../types';

const {
  saveSessionMetaMock,
  deleteSessionMock,
  loadPersistedMock,
  terminalKillMock,
  loadTerminalSessionsMock,
  saveTerminalSessionMock,
  deleteTerminalSessionMock,
  touchCwdMock,
  notifyMock,
} = vi.hoisted(() => {
  const resolved = (..._args: unknown[]) => Promise.resolve(undefined);
  return {
    saveSessionMetaMock: vi.fn(resolved),
    deleteSessionMock: vi.fn(resolved),
    loadPersistedMock: vi.fn((..._args: unknown[]) => Promise.resolve([] as unknown[])),
    terminalKillMock: vi.fn(resolved),
    loadTerminalSessionsMock: vi.fn((..._args: unknown[]) => Promise.resolve([] as unknown[])),
    saveTerminalSessionMock: vi.fn(resolved),
    deleteTerminalSessionMock: vi.fn(resolved),
    touchCwdMock: vi.fn(resolved),
    notifyMock: vi.fn(),
  };
});

vi.mock('../../lib/api/sessions', () => ({
  saveSessionMeta: saveSessionMetaMock,
  deleteSession: deleteSessionMock,
  loadPersistedSessions: loadPersistedMock,
  terminalKill: terminalKillMock,
}));

vi.mock('../../features/terminal/api', () => ({
  loadTerminalSessions: loadTerminalSessionsMock,
  saveTerminalSession: saveTerminalSessionMock,
  deleteTerminalSession: deleteTerminalSessionMock,
  touchTerminalSessionCwd: touchCwdMock,
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(() => Promise.resolve(undefined)) }));

type Slice = Pick<
  HaruStore,
  | 'currentDir'
  | 'terminalTabs'
  | 'activeTerminalTabId'
  | 'activeTerminalPtyId'
  | 'terminalVisible'
  | 'createTerminalTab'
  | 'closeTerminalTab'
  | 'restoreTerminalTabs'
  | 'clearAllTerminalTabs'
  | 'addNotification'
>;

function makeStore(currentDir = '/repo') {
  const creator = createTerminalSlice as unknown as StateCreator<Slice>;
  return create<Slice>()((set, get) => ({
    ...creator(set, get, {} as never),
    currentDir,
    terminalVisible: false,
    addNotification: notifyMock,
  }));
}

const record = (over: Record<string, unknown> = {}) => ({
  id: 't1',
  project_dir: '/repo',
  cwd: '/repo/sub',
  shell: null,
  title: 'Terminal',
  rows: 24,
  cols: 80,
  created_at: Date.now() - 60_000,
  last_active: Date.now() - 30_000,
  cwd_exists: true,
  ...over,
});

let store: ReturnType<typeof makeStore>;

beforeEach(() => {
  _resetPendingTerminalTabs();
  _resetPtyOwners();
  localStorage.clear();
  for (const mock of [
    saveSessionMetaMock,
    deleteSessionMock,
    loadPersistedMock,
    terminalKillMock,
    loadTerminalSessionsMock,
    saveTerminalSessionMock,
    deleteTerminalSessionMock,
    touchCwdMock,
    notifyMock,
  ]) {
    mock.mockClear();
  }
  loadTerminalSessionsMock.mockResolvedValue([]);
  loadPersistedMock.mockResolvedValue([]);
  store = makeStore();
});

afterEach(() => {
  vi.useRealTimers();
});

describe('pruneTerminalTabsForPersist', () => {
  const tabs = [
    { id: 'a', title: 'A', cwd: '/repo', created_at: 1, last_active: 10 },
    { id: 'b', title: 'B', cwd: '/repo', created_at: 2, last_active: 20 },
    { id: 'c', title: 'C', cwd: '/repo', created_at: 3, last_active: 30 },
  ];

  it('persists only the active tab', () => {
    expect(pruneTerminalTabsForPersist(tabs, 'b').map((t) => t.id)).toEqual(['b']);
  });

  it('falls back to the most recently active tab', () => {
    expect(pruneTerminalTabsForPersist(tabs, null).map((t) => t.id)).toEqual(['c']);
    expect(pruneTerminalTabsForPersist(tabs, 'missing').map((t) => t.id)).toEqual(['c']);
  });

  it('persists nothing for an empty list', () => {
    expect(pruneTerminalTabsForPersist([], 'a')).toEqual([]);
    expect(pruneTerminalTabsForPersist(undefined, 'a')).toEqual([]);
  });
});

describe('tab cap', () => {
  it('refuses tab number MAX_TERMINAL_TABS + 1 with a clear message', async () => {
    for (let i = 0; i < MAX_TERMINAL_TABS; i += 1) {
      await store.getState().createTerminalTab('/repo');
    }
    expect(store.getState().terminalTabs).toHaveLength(MAX_TERMINAL_TABS);

    await store.getState().createTerminalTab('/repo');

    expect(store.getState().terminalTabs).toHaveLength(MAX_TERMINAL_TABS);
    expect(notifyMock).toHaveBeenCalledWith(
      expect.stringMatching(/Terminal limit reached.*max 8 terminals/),
      'info',
    );
  });
});

describe('boot restore cap', () => {
  it('restores only the last active tab and prunes the other records', async () => {
    const now = Date.now();
    loadTerminalSessionsMock.mockResolvedValue([
      record({ id: 't1', last_active: now - 40_000 }),
      record({ id: 't2', title: 'chosen', last_active: now - 30_000 }),
      record({ id: 't3', last_active: now - 20_000 }),
      record({ id: 't4', last_active: now - 10_000 }),
    ]);
    store.setState({ activeTerminalTabId: 't2' });

    await store.getState().restoreTerminalTabs('/repo');

    const tabs = store.getState().terminalTabs;
    expect(tabs.map((t) => t.id)).toEqual(['t2']);
    expect(store.getState().activeTerminalTabId).toBe('t2');
    const deleted = deleteTerminalSessionMock.mock.calls.map((c) => c[1]).sort();
    expect(deleted).toEqual(['t1', 't3', 't4']);
    const legacyDeleted = deleteSessionMock.mock.calls.map((c) => c[1]).sort();
    expect(legacyDeleted).toEqual(['t1', 't3', 't4']);
  });

  it('without a recorded active tab, restores the most recently active', async () => {
    const now = Date.now();
    loadTerminalSessionsMock.mockResolvedValue([
      record({ id: 'old', last_active: now - 50_000 }),
      record({ id: 'new', last_active: now - 5_000 }),
    ]);

    await store.getState().restoreTerminalTabs('/repo');

    expect(store.getState().terminalTabs.map((t) => t.id)).toEqual(['new']);
    expect(store.getState().activeTerminalTabId).toBe('new');
  });

  it('prunes a stale-only record instead of resurrecting it', async () => {
    loadTerminalSessionsMock.mockResolvedValue([
      record({ id: 'stale', last_active: Date.now() - 31 * 24 * 60 * 60 * 1000 }),
    ]);

    await store.getState().restoreTerminalTabs('/repo');

    expect(store.getState().terminalTabs).toEqual([]);
    expect(deleteTerminalSessionMock).toHaveBeenCalledWith('/repo', 'stale');
  });

  it('prunes a dead-cwd record instead of resurrecting it', async () => {
    loadTerminalSessionsMock.mockResolvedValue([
      record({ id: 'dead', cwd: '/repo/gone', cwd_exists: false }),
    ]);

    await store.getState().restoreTerminalTabs('/repo');

    expect(store.getState().terminalTabs).toEqual([]);
    expect(deleteTerminalSessionMock).toHaveBeenCalledWith('/repo', 'dead');
  });
});

describe('close kills the PTY and its records', () => {
  async function createTabs(count: number): Promise<string[]> {
    const ids: string[] = [];
    for (let i = 0; i < count; i += 1) {
      await store.getState().createTerminalTab('/repo');
      ids.push(store.getState().terminalTabs[i].id);
    }
    return ids;
  }

  it('close-all kills every live PTY, deletes every record, leaves no tabs', async () => {
    const [a, b] = await createTabs(2);
    registerTerminalPty(a, 'pty-a');
    registerTerminalPty(b, 'pty-b');
    deleteTerminalSessionMock.mockClear();
    deleteSessionMock.mockClear();

    await store.getState().clearAllTerminalTabs();

    const state = store.getState();
    expect(state.terminalTabs).toEqual([]);
    expect(state.activeTerminalTabId).toBeNull();
    expect(terminalKillMock).toHaveBeenCalledWith('pty-a');
    expect(terminalKillMock).toHaveBeenCalledWith('pty-b');
    expect(terminalPtyForTab(a)).toBeNull();
    expect(terminalPtyForTab(b)).toBeNull();
    expect(deleteTerminalSessionMock.mock.calls.map((c) => c[1]).sort()).toEqual([a, b].sort());
    expect(deleteSessionMock.mock.calls.map((c) => c[1]).sort()).toEqual([a, b].sort());
  });

  it('close others kills only the other PTYs and keeps the active tab', async () => {
    const [a, keep, c] = await createTabs(3);
    registerTerminalPty(a, 'pty-a');
    registerTerminalPty(keep, 'pty-keep');
    registerTerminalPty(c, 'pty-c');

    await closeOtherTerminalTabs(keep);

    expect(store.getState().terminalTabs.map((t) => t.id)).toEqual([keep]);
    expect(terminalKillMock).toHaveBeenCalledWith('pty-a');
    expect(terminalKillMock).toHaveBeenCalledWith('pty-c');
    expect(terminalKillMock).not.toHaveBeenCalledWith('pty-keep');
    expect(terminalPtyForTab(keep)).toBe('pty-keep');
  });

  it('a debounced session write scheduled before close never fires', async () => {
    const [tabId] = await createTabs(1);
    saveTerminalSessionMock.mockClear();
    vi.useFakeTimers();

    persistTerminalTabGeometry(tabId, 40, 120);
    await store.getState().closeTerminalTab(tabId);
    vi.advanceTimersByTime(1_000);

    expect(saveTerminalSessionMock).not.toHaveBeenCalled();
    expect(store.getState().terminalTabs).toEqual([]);
  });
});
