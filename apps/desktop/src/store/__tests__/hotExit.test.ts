/**
 * Hot exit: an unsaved buffer must survive a reload or a crash.
 *
 * The tab's text lives in its `slidePanelTabs` entry, so persisting the tab list
 * IS the hot-exit mechanism - as long as the text is not stripped on the way out
 * and the size caps degrade to "re-read from disk" rather than to a blank tab.
 * The dirty marker is persisted for the same reason: it is what lights the tab
 * dot and what the window-close guard reads.
 */
import { describe, it, expect, beforeEach } from 'vitest';

import { useStore, partializeTabContent, HOT_EXIT_MAX_TAB_BYTES, HOT_EXIT_MAX_TOTAL_BYTES } from '../index';

const A = 'C:/p/src/a.ts';
const B = 'C:/p/src/b.ts';

type PersistedPayload = {
  slidePanelTabs?: { path: string; name: string; kind: string; content?: string }[];
  dirtyFiles?: string[];
};

function persisted(): PersistedPayload {
  const raw = localStorage.getItem('haru-storage');
  if (!raw) return {};
  return (JSON.parse(raw) as { state?: PersistedPayload }).state ?? {};
}

beforeEach(() => {
  localStorage.clear();
  useStore.setState({
    slidePanelTabs: [],
    slidePanes: [{ id: 'main', tabs: [], active: null }],
    dirtyFiles: [],
  });
});

describe('partializeTabContent', () => {
  it('keeps text for a text tab - the strip is what made restored tabs blank', () => {
    const out = partializeTabContent(
      [{ path: A, name: 'a.ts', kind: 'text', content: 'hello' }],
      [],
    );
    expect(out).toEqual([{ path: A, name: 'a.ts', kind: 'text', content: 'hello' }]);
  });

  it('never persists a non-text tab, whatever it is carrying', () => {
    const out = partializeTabContent(
      [
        { path: 'view:agents', name: 'Agents', kind: 'view', content: 'x' },
        { path: A, name: 'a.ts', kind: 'image', content: 'y' },
      ],
      [],
    );
    for (const t of out) expect(t.content).toBeUndefined();
  });

  it('preserves the live tab-strip order while capping in path order', () => {
    const tabs = [
      { path: 'C:/p/z.ts', name: 'z.ts', kind: 'text', content: 'z' },
      { path: 'C:/p/a.ts', name: 'a.ts', kind: 'text', content: 'a' },
    ];
    const out = partializeTabContent(tabs, []);
    expect(out.map((t) => t.path)).toEqual(['C:/p/z.ts', 'C:/p/a.ts']);
  });

  it('strips a clean buffer that is over the per-tab cap (falls back to disk)', () => {
    const big = 'x'.repeat(HOT_EXIT_MAX_TAB_BYTES + 1);
    const [tab] = partializeTabContent([{ path: A, name: 'a.ts', kind: 'text', content: big }], []);
    expect(tab.content).toBeUndefined();
  });

  it('still hot-exits a DIRTY buffer that is over the per-tab cap', () => {
    const big = 'x'.repeat(HOT_EXIT_MAX_TAB_BYTES + 1);
    const [tab] = partializeTabContent([{ path: A, name: 'a.ts', kind: 'text', content: big }], [A]);
    expect(tab.content).toHaveLength(big.length);
  });

  it('enforces the total cap and admits deterministically (path order)', () => {
    const chunk = 'y'.repeat(HOT_EXIT_MAX_TAB_BYTES);
    const tabs = [
      { path: 'C:/p/aaa.ts', name: 'aaa.ts', kind: 'text', content: chunk },
      { path: 'C:/p/zzz.ts', name: 'zzz.ts', kind: 'text', content: chunk },
    ];
    // Total cap is a multiple of the per-tab cap, so the exact number admitted
    // depends only on the caps - assert the invariant that matters: the sum
    // never exceeds the total.
    const out = partializeTabContent(tabs, []);
    const total = out.reduce((n, t) => n + (t.content?.length ?? 0), 0);
    expect(total).toBeLessThanOrEqual(HOT_EXIT_MAX_TOTAL_BYTES);
    // Same input ? same subset, on every restart.
    expect(partializeTabContent(tabs, []).map((t) => t.path)).toEqual(out.map((t) => t.path));
  });
});

describe('the persisted store payload', () => {
  it('round-trips text-tab content and the unsaved marker', () => {
    useStore.setState({
      slidePanelTabs: [
        { path: A, name: 'a.ts', kind: 'text', content: 'const a = 1;' },
        { path: B, name: 'b.ts', kind: 'text', content: 'const b = 2;' },
      ],
      slidePanes: [{ id: 'main', tabs: [A, B], active: A }],
      dirtyFiles: [B],
    });

    const state = persisted();
    expect(state.slidePanelTabs).toEqual([
      { path: A, name: 'a.ts', kind: 'text', content: 'const a = 1;' },
      { path: B, name: 'b.ts', kind: 'text', content: 'const b = 2;' },
    ]);
    expect(state.dirtyFiles).toEqual([B]);
  });

  it('never persists a dirty marker whose tab is closed', () => {
    useStore.setState({
      slidePanelTabs: [{ path: A, name: 'a.ts', kind: 'text', content: 'x' }],
      slidePanes: [{ id: 'main', tabs: [A], active: A }],
      dirtyFiles: [A, 'C:/p/gone.ts'],
    });
    expect(persisted().dirtyFiles).toEqual([A]);
  });
});
