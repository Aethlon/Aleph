import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { create, StateCreator, StoreApi, UseBoundStore } from 'zustand';
import { HaruStore, GitStatus } from '../types';

// -- Mock Tauri for the git refresh pipeline -----------------------------
const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

vi.mock('../../lib/api/sessions', () => ({
  saveSessionMeta: vi.fn(),
  deleteSession: vi.fn(),
  loadPersistedSessions: vi.fn(() => Promise.resolve([])),
}));

import { createTerminalSlice, _resetGitRefreshState } from '../terminalStore';

// -- Store factory: REAL terminal slice + stub app-side git loaders ------

function makeStatus(over: Partial<GitStatus> = {}): GitStatus {
  return {
    head: 'abc1234',
    branch: 'main',
    changed: 0,
    staged: 0,
    modified: 0,
    untracked: 0,
    conflicted: 0,
    ahead: 0,
    behind: 0,
    ...over,
  };
}

let statusPayload: GitStatus | null;

interface TestHarness {
  store: UseBoundStore<StoreApi<HaruStore>>;
  mocks: {
    loadGitFileList: ReturnType<typeof vi.fn>;
    loadGitBranches: ReturnType<typeof vi.fn>;
    loadGitLogRich: ReturnType<typeof vi.fn>;
    loadGitStash: ReturnType<typeof vi.fn>;
    loadGitRemotes: ReturnType<typeof vi.fn>;
  };
}

function createTestStore(): TestHarness {
  const mocks = {
    loadGitFileList: vi.fn(async () => {}),
    loadGitBranches: vi.fn(async () => {}),
    loadGitLogRich: vi.fn(async () => {}),
    loadGitStash: vi.fn(async () => {}),
    loadGitRemotes: vi.fn(async () => {}),
  };

  // The real terminal slice plus the app-slice collaborators the pipeline
  // touches. Everything else on HaruStore is untouched by it, hence the cast
  // to the full store type at this genuine partial-harness boundary.
  const creator: StateCreator<HaruStore, [], [], HaruStore> = (set, get) =>
    ({
    ...createTerminalSlice(set as never, get as never, undefined as never),
    gitRepoPresent: false,
    gitStatus: null,
    gitFileList: [],
    gitBranches: [],
    gitLogRich: [],
    gitStashes: [],
    // Mirrors appStore.loadGitStatus: probe via invoke + write-through with a
    // fresh object identity each time (like a real backend payload would).
    loadGitStatus: async () => {
      const dir = get().currentDir;
      if (!dir) return;
      const present = await invokeMock('git_is_repo', { dir });
      set({ gitRepoPresent: present });
      const status = await invokeMock('git_status', { dir });
      set({ gitStatus: status ? JSON.parse(JSON.stringify(status)) : null });
    },
    ...mocks,
    addNotification: vi.fn(),
  }) as unknown as HaruStore;

  return { store: create<HaruStore>()(creator), mocks };
}

const DIR = '/test/repo';

const probeCount = () =>
  invokeMock.mock.calls.filter((c: unknown[]) => c[0] === 'git_is_repo').length;

async function flush() {
  // Clear the 350ms debounce window, then drain the chained microtasks.
  await vi.advanceTimersByTimeAsync(400);
  await vi.advanceTimersByTimeAsync(10);
}

beforeEach(() => {
  _resetGitRefreshState();
  statusPayload = makeStatus();
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd: string) => {
    switch (cmd) {
      case 'git_is_repo': return true;
      case 'git_status': return statusPayload;
      default: return [];
    }
  });
  vi.useFakeTimers();
});

afterEach(() => {
  _resetGitRefreshState();
  vi.useRealTimers();
});

describe('refreshGit - coalescing pipeline', () => {
  it('coalesces two rapid calls into ONE debounced run', async () => {
    const { store, mocks } = createTestStore();
    store.setState({ currentDir: DIR });

    store.getState().refreshGit(DIR);
    store.getState().refreshGit(DIR);

    // Nothing runs before the trailing debounce window elapses.
    await vi.advanceTimersByTimeAsync(349);
    expect(probeCount()).toBe(0);

    await flush();

    expect(probeCount()).toBe(1);
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitBranches).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitLogRich).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitStash).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitRemotes).toHaveBeenCalledTimes(1);
    expect(store.getState().gitRepoPresent).toBe(true);
    expect(store.getState().gitStatus?.head).toBe('abc1234');
  });

  it('dedupes against an in-flight run instead of stacking invokes', async () => {
    const { store, mocks } = createTestStore();
    store.setState({ currentDir: DIR });

    // Hold the probe hostage so the first run stays in flight.
    let release!: () => void;
    const gate = new Promise<void>((r) => { release = r; });
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_is_repo') return true;
      if (cmd === 'git_status') return gate.then(() => JSON.parse(JSON.stringify(statusPayload)));
      return [];
    });

    store.getState().refreshGit(DIR);
    await vi.advanceTimersByTimeAsync(350); // run starts, now blocked on git_status
    expect(probeCount()).toBe(1);

    // A force arriving mid-flight must join - never start a second run.
    store.getState().forceRefreshGit(DIR);
    await vi.advanceTimersByTimeAsync(50);
    expect(probeCount()).toBe(1);

    release();
    await flush();

    expect(probeCount()).toBe(1);
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(1);

    // No queued duplicate fires after completion either.
    await vi.advanceTimersByTimeAsync(1000);
    expect(probeCount()).toBe(1);
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(1);
  });

  it('hash gate: unchanged HEAD+status skips downstream loads but still writes status', async () => {
    const { store, mocks } = createTestStore();
    store.setState({ currentDir: DIR });

    store.getState().refreshGit(DIR);
    await flush();
    expect(probeCount()).toBe(1);
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(1);

    // Second identical refresh: probe runs, downstream is skipped.
    store.getState().refreshGit(DIR);
    await flush();

    expect(probeCount()).toBe(2);
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitBranches).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitLogRich).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitStash).toHaveBeenCalledTimes(1);
    expect(mocks.loadGitRemotes).toHaveBeenCalledTimes(1);
    // ...but fresh status data still landed in the store.
    expect(store.getState().gitStatus).toEqual(makeStatus());
  });

  it('hash gate: changed status payload triggers downstream loads again', async () => {
    const { store, mocks } = createTestStore();
    store.setState({ currentDir: DIR });

    store.getState().refreshGit(DIR);
    await flush();
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(1);

    statusPayload = makeStatus({ head: 'def5678', modified: 2 });
    store.getState().refreshGit(DIR);
    await flush();

    expect(probeCount()).toBe(2);
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(2);
    expect(store.getState().gitStatus?.head).toBe('def5678');
  });

  it('forceRefreshGit bypasses the hash gate even when nothing changed', async () => {
    const { store, mocks } = createTestStore();
    store.setState({ currentDir: DIR });

    store.getState().refreshGit(DIR);
    await flush();
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(1);

    store.getState().forceRefreshGit(DIR);
    await flush();

    expect(probeCount()).toBe(2);
    expect(mocks.loadGitFileList).toHaveBeenCalledTimes(2);
    expect(mocks.loadGitBranches).toHaveBeenCalledTimes(2);
    expect(mocks.loadGitLogRich).toHaveBeenCalledTimes(2);
    expect(mocks.loadGitStash).toHaveBeenCalledTimes(2);
    expect(mocks.loadGitRemotes).toHaveBeenCalledTimes(2);
  });

  it('skips downstream loads entirely when the dir is not a repo', async () => {
    const { store, mocks } = createTestStore();
    store.setState({ currentDir: '/plain/folder' });

    invokeMock.mockImplementation(async (cmd: string) =>
      cmd === 'git_is_repo' ? false : null
    );

    store.getState().refreshGit('/plain/folder');
    await flush();

    expect(probeCount()).toBe(1);
    expect(store.getState().gitRepoPresent).toBe(false);
    expect(mocks.loadGitFileList).not.toHaveBeenCalled();
    expect(mocks.loadGitLogRich).not.toHaveBeenCalled();
  });

  it('aborts when currentDir moved on before the debounce fires', async () => {
    const { store, mocks } = createTestStore();
    store.setState({ currentDir: DIR });

    store.getState().refreshGit(DIR);
    // User switches project before the window elapses.
    store.setState({ currentDir: '/other/project' });
    await flush();

    expect(probeCount()).toBe(0);
    expect(mocks.loadGitFileList).not.toHaveBeenCalled();
  });
});
