/**
 * The v11 persist migration for terminal state.
 *
 * Legacy blobs can carry dozens of persisted terminal tabs - each one a
 * shell spawned on boot - plus a split layout. v11 clears that legacy
 * tab/split state exactly once; from then on only the last active tab is
 * persisted (partialize prune) and the DB restore caps at one tab.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';

const { invokeMock, emitToAgentMock } = vi.hoisted(() => ({
  invokeMock: vi.fn().mockResolvedValue(undefined),
  emitToAgentMock: vi.fn().mockResolvedValue(true),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('../../lib/windowAgent', () => ({
  XW_EVENTS: { themeChanged: 'haru-xw:theme-changed' },
  emitToAgentWindow: emitToAgentMock,
}));

const LAYOUT_KEY = 'haru:terminal-split-layout';

const legacyTab = (id: string) => ({
  id,
  title: `Terminal ${id}`,
  cwd: '/repo',
  created_at: 1_000,
  last_active: 2_000,
});

function seed(state: Record<string, unknown>, version: number) {
  localStorage.setItem('haru-storage', JSON.stringify({ state, version }));
}

/** Re-import the store so `persist` rehydrates from the seeded blob. */
async function rehydrate() {
  vi.resetModules();
  const mod = await import('../index');
  return mod.useStore;
}

beforeEach(() => {
  localStorage.clear();
});

afterEach(() => {
  vi.resetModules();
});

describe('v11 terminal persist migration', () => {
  it('clears legacy tabs, the active tab id, split pref and the split layout', async () => {
    seed(
      {
        terminalTabs: [legacyTab('t1'), legacyTab('t2'), legacyTab('t3')],
        activeTerminalTabId: 't2',
        terminalSplitPref: 3,
      },
      10,
    );
    localStorage.setItem(LAYOUT_KEY, JSON.stringify({ version: 1, tree: { kind: 'leaf', paneId: 'primary' } }));

    const useStore = await rehydrate();
    const state = useStore.getState();
    expect(state.terminalTabs).toEqual([]);
    expect(state.activeTerminalTabId).toBeNull();
    expect(state.terminalSplitPref).toBe(1);
    expect(localStorage.getItem(LAYOUT_KEY)).toBeNull();
  });

  it('leaves an already-migrated (v11) blob alone, so it does not run twice', async () => {
    seed(
      {
        terminalTabs: [legacyTab('only')],
        activeTerminalTabId: 'only',
        terminalSplitPref: 2,
      },
      11,
    );

    const useStore = await rehydrate();
    const state = useStore.getState();
    expect(state.terminalTabs.map((t) => t.id)).toEqual(['only']);
    expect(state.activeTerminalTabId).toBe('only');
    expect(state.terminalSplitPref).toBe(2);
  });

  it('persists only the last active tab from a live session', async () => {
    const useStore = await rehydrate();
    useStore.setState({
      terminalTabs: [
        { ...legacyTab('a'), last_active: 10 },
        { ...legacyTab('b'), last_active: 20 },
        { ...legacyTab('c'), last_active: 30 },
      ],
      activeTerminalTabId: 'b',
    });

    const raw = localStorage.getItem('haru-storage');
    expect(raw).toBeTruthy();
    const persisted = JSON.parse(raw as string) as {
      state: { terminalTabs?: Array<{ id: string }>; activeTerminalTabId?: string | null };
    };
    expect(persisted.state.terminalTabs?.map((t) => t.id)).toEqual(['b']);
    expect(persisted.state.activeTerminalTabId).toBe('b');
  });
});
