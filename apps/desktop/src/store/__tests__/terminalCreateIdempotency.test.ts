// Guards against the terminal fan-out: a logical terminal (cwd + title + shell)
// must be created at most once, no matter how many times a StrictMode-doubled
// effect or a re-armed auto-create calls `createTerminalTab` in the same tick.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { create, type StateCreator } from 'zustand';
import { createTerminalSlice, _resetPendingTerminalTabs, nextTerminalTitle } from '../terminalStore';
import type { HaruStore } from '../types';

const { saveSessionMetaMock } = vi.hoisted(() => ({ saveSessionMetaMock: vi.fn() }));

vi.mock('../../lib/api/sessions', () => ({
  saveSessionMeta: saveSessionMetaMock,
  deleteSession: vi.fn(),
  loadPersistedSessions: vi.fn(() => Promise.resolve([])),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

// Only the slice members these tests touch have to be present; the real
// implementation reads `currentDir` and calls `setTerminalVisible`.
type Slice = Pick<
  HaruStore,
  'currentDir' | 'terminalTabs' | 'activeTerminalTabId' | 'terminalVisible' | 'createTerminalTab' | 'setTerminalVisible'
>;

function makeStore(currentDir = '/repo') {
  const creator = createTerminalSlice as unknown as StateCreator<Slice>;
  return create<Slice>()((set, get) => ({
    // Slice defaults first so the harness's own values win.
    ...creator(set, get, {} as never),
    currentDir,
    terminalVisible: false,
  }));
}

let store: ReturnType<typeof makeStore>;

beforeEach(() => {
  _resetPendingTerminalTabs();
  saveSessionMetaMock.mockReset();
  saveSessionMetaMock.mockResolvedValue(undefined);
  store = makeStore();
});

describe('nextTerminalTitle', () => {
  it('numbers live tabs from 1, not from a stale historical count', () => {
    expect(nextTerminalTitle([])).toBe('Terminal 1');
    expect(nextTerminalTitle([{ title: 'Terminal 1' }, { title: 'Terminal 2' }])).toBe('Terminal 3');
  });

  it('fills the lowest free number after tabs are closed', () => {
    expect(nextTerminalTitle([{ title: 'Terminal 1' }, { title: 'Terminal 3' }])).toBe('Terminal 2');
  });

  it('never duplicates a custom tab title', () => {
    expect(nextTerminalTitle([{ title: 'Terminal 1' }, { title: 'dev server' }])).toBe('Terminal 2');
  });
});

describe('createTerminalTab idempotency', () => {
  it('creates exactly one tab for two concurrent calls with the same identity', async () => {
    // This is the StrictMode shape: effect setup runs twice before either
    // awaited continuation completes.
    await Promise.all([
      store.getState().createTerminalTab('/repo'),
      store.getState().createTerminalTab('/repo'),
    ]);
    expect(store.getState().terminalTabs).toHaveLength(1);
  });

  it('creates one tab for N concurrent calls with the same identity', async () => {
    await Promise.all(
      Array.from({ length: 8 }, () => store.getState().createTerminalTab('/repo')),
    );
    expect(store.getState().terminalTabs).toHaveLength(1);
  });

  it('persists the tab exactly once', async () => {
    await Promise.all([
      store.getState().createTerminalTab('/repo'),
      store.getState().createTerminalTab('/repo'),
    ]);
    expect(saveSessionMetaMock).toHaveBeenCalledTimes(1);
  });

  it('still allows a second tab once the first call has settled', async () => {
    // A deliberate second action (another click, another task) is a different
    // event, not a duplicate - the guard must not latch.
    await store.getState().createTerminalTab('/repo');
    await store.getState().createTerminalTab('/repo');
    expect(store.getState().terminalTabs).toHaveLength(2);
    expect(store.getState().terminalTabs.map((t) => t.title)).toEqual(['Terminal 1', 'Terminal 2']);
  });

  it('keeps the reservation keyed on the full identity, not just cwd', async () => {
    const [a, b] = await Promise.all([
      store.getState().createTerminalTab('/repo', 'Task: build'),
      store.getState().createTerminalTab('/repo', 'Task: test'),
    ]);
    void a;
    void b;
    expect(store.getState().terminalTabs.map((t) => t.title)).toEqual(['Task: build', 'Task: test']);
  });

  it('treats a different shell as a different logical terminal', async () => {
    await Promise.all([
      store.getState().createTerminalTab('/repo', undefined, '/bin/zsh'),
      store.getState().createTerminalTab('/repo', undefined, '/bin/bash'),
    ]);
    expect(store.getState().terminalTabs).toHaveLength(2);
  });

  it('makes the new tab active and the panel visible', async () => {
    await store.getState().createTerminalTab('/repo');
    const state = store.getState();
    expect(state.activeTerminalTabId).toBe(state.terminalTabs[0].id);
    expect(state.terminalVisible).toBe(true);
  });

  it('falls back to currentDir when no cwd is given', async () => {
    await store.getState().createTerminalTab();
    expect(store.getState().terminalTabs[0].cwd).toBe('/repo');
  });

  it('releases the reservation even when persistence fails', async () => {
    saveSessionMetaMock.mockRejectedValueOnce(new Error('disk full'));
    await store.getState().createTerminalTab('/repo');
    // The tab exists, and a later deliberate call is not swallowed.
    await store.getState().createTerminalTab('/repo');
    expect(store.getState().terminalTabs).toHaveLength(2);
  });
});
