/**
 * The v8 persist migration for the app text scale.
 *
 * The scale used to be 18-30px with `--font-3xs` pinned to the base, which made
 * 18px the *floor* - the value the UI labelled "Small" and the only one a user
 * who never touched the slider could hold. The scale is now 9-22px, where 18px
 * sits near the top and every string paints enormous. Because 18 is still a
 * legal value in the new range, plain clamping does nothing: the blob has to be
 * rewritten, once, or the user keeps the huge text and concludes the fix missed
 * them. Pinned here because a persist migration that stops firing is invisible.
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

/** The current on-disk schema version, bumped by this migration. */
const CURRENT_VERSION = 11;

function seed(state: Record<string, unknown>, version: number) {
  localStorage.setItem('haru-storage', JSON.stringify({ state, version }));
}

/** Re-import the store so `persist` rehydrates from the seeded blob. */
async function rehydrate() {
  vi.resetModules();
  const mod = await import('../index');
  return mod.useStore.getState().appFontSize;
}

beforeEach(() => {
  localStorage.clear();
});

afterEach(() => {
  vi.resetModules();
});

describe('v8 app text scale migration', () => {
  it('remaps the legacy 18px floor, which meant "as small as this app goes"', async () => {
    seed({ appFontSize: 18 }, 7);
    expect(await rehydrate()).toBe(13);
  });

  it('keeps a deliberate larger size, clamped to the new ceiling', async () => {
    // 24 was a real choice under the old 18-30 range. It is still a deliberate
    // "large" choice, but the new scale ends at 22, so hydration takes the
    // ceiling rather than treating it as corrupt.
    seed({ appFontSize: 24 }, 7);
    const { APP_FONT_SIZE_MAX } = await import('../uiStore');
    expect(await rehydrate()).toBe(APP_FONT_SIZE_MAX);
  });

  it('leaves an already-migrated blob alone, so it does not run twice', async () => {
    seed({ appFontSize: 13 }, CURRENT_VERSION);
    expect(await rehydrate()).toBe(13);
    seed({ appFontSize: 16 }, CURRENT_VERSION);
    expect(await rehydrate()).toBe(16);
  });

  it('repairs an out-of-range size even when the blob is already at the current version', async () => {
    // A blob written before the floor moved can still carry the current
    // version: migrations do not run again, so hydration has to normalise it.
    seed({ appFontSize: 10 }, CURRENT_VERSION);
    const { APP_FONT_SIZE_DEFAULT } = await import('../uiStore');
    expect(await rehydrate()).toBe(APP_FONT_SIZE_DEFAULT);
  });

  it('does not invent a size for a blob that never had one', async () => {
    seed({}, CURRENT_VERSION - 1);
    const mod = await import('../index');
    const { APP_FONT_SIZE_DEFAULT } = await import('../uiStore');
    expect(mod.useStore.getState().appFontSize).toBe(APP_FONT_SIZE_DEFAULT);
  });
});