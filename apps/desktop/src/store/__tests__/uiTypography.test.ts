/**
 * The typography + zoom settings are the ones the user reported as "I changed
 * it and nothing happened", so each of the four failure modes that produced that
 * symptom is pinned here:
 *
 *  1. the setter clamps to the advertised bounds (9-22px), so the UI cannot offer
 *     a value the store will silently refuse;
 *  2. the setter writes BOTH `--font-size-base` and the root `font-size`, which
 *     is what `rem`-based chrome and the token scale actually read;
 *  3. the value is in the persisted blob, so it survives a reload;
 *  4. the change is broadcast to the agent window, which is a separate document
 *     and cannot see this window's CSS writes.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';

const { invokeMock, emitToAgentMock } = vi.hoisted(() => ({
  invokeMock: vi.fn().mockResolvedValue(undefined),
  emitToAgentMock: vi.fn().mockResolvedValue(true),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('../../lib/windowAgent', () => ({
  XW_EVENTS: { themeChanged: 'haru-xw:theme-changed' },
  emitToAgentWindow: emitToAgentMock,
}));

import { useStore } from '../index';
import {
  APP_FONT_SIZE_MIN,
  APP_FONT_SIZE_MAX,
  APP_FONT_SIZE_DEFAULT,
  APP_ZOOM_MIN,
  APP_ZOOM_MAX,
  TERMINAL_FONT_SIZE_MIN,
  TERMINAL_FONT_SIZE_MAX,
  clampAppFontSize,
  clampAppZoom,
  appFontStack,
  applyAppFontSizeToDom,
  applyAppFontFamilyToDom,
  applyAppZoomToDom,
} from '../uiStore';

function rootStyle(): CSSStyleDeclaration {
  return document.documentElement.style;
}

function persisted(): Record<string, unknown> {
  const raw = localStorage.getItem('haru-storage');
  if (!raw) return {};
  return ((JSON.parse(raw) as { state?: Record<string, unknown> }).state ?? {});
}

beforeEach(() => {
  localStorage.clear();
  document.documentElement.removeAttribute('style');
  emitToAgentMock.mockClear();
  useStore.setState({
    appFontSize: APP_FONT_SIZE_MIN,
    appFontFamily: 'DM Sans',
    appZoom: 1,
    terminalFontSize: 16,
    terminalSettings: { ...useStore.getState().terminalSettings, font_size: 14 },
  });
});

describe('app text size', () => {
  it('spans 13px to 22px, and the default sits inside that range', () => {
    expect(APP_FONT_SIZE_MIN).toBe(13);
    expect(APP_FONT_SIZE_MAX).toBe(22);
    expect(APP_FONT_SIZE_DEFAULT).toBeGreaterThanOrEqual(APP_FONT_SIZE_MIN);
    expect(APP_FONT_SIZE_DEFAULT).toBeLessThanOrEqual(APP_FONT_SIZE_MAX);
  });

  it('clamps what the setter is given, in both directions', () => {
    expect(clampAppFontSize(2)).toBe(APP_FONT_SIZE_DEFAULT);
    expect(clampAppFontSize(9)).toBe(APP_FONT_SIZE_DEFAULT);
    expect(clampAppFontSize(16)).toBe(16);
    expect(clampAppFontSize(22)).toBe(22);
    expect(clampAppFontSize(400)).toBe(APP_FONT_SIZE_MAX);
    expect(clampAppFontSize(Number.NaN)).toBe(APP_FONT_SIZE_DEFAULT);
  });

  it('writes the token base and the root font-size, not just one of them', () => {
    useStore.getState().setAppFontSize(19);
    expect(useStore.getState().appFontSize).toBe(19);
    expect(rootStyle().getPropertyValue('--font-size-base')).toBe('19px');
    expect(rootStyle().fontSize).toBe('19px');
  });

  it('replaces a below-floor legacy size with the readable default', () => {
    useStore.getState().setAppFontSize(4);
    expect(useStore.getState().appFontSize).toBe(APP_FONT_SIZE_DEFAULT);
    expect(rootStyle().getPropertyValue('--font-size-base')).toBe(`${APP_FONT_SIZE_DEFAULT}px`);
  });

  it('clamps above the ceiling instead of storing an unrenderable size', () => {
    useStore.getState().setAppFontSize(64);
    expect(useStore.getState().appFontSize).toBe(APP_FONT_SIZE_MAX);
    expect(rootStyle().getPropertyValue('--font-size-base')).toBe(`${APP_FONT_SIZE_MAX}px`);
  });

  it('is persisted, so it survives a reload', () => {
    useStore.getState().setAppFontSize(21);
    expect(persisted().appFontSize).toBe(21);
  });

  it('tells the agent window, which is a separate document', async () => {
    useStore.getState().setAppFontSize(13);
    // The broadcast is a dynamic import, so let the microtask queue drain.
    await vi.waitFor(() => expect(emitToAgentMock).toHaveBeenCalled());
    expect(emitToAgentMock.mock.calls[0][0]).toBe('haru-xw:theme-changed');
    // The receiver re-reads the persisted blob, so the write must land first.
    expect(persisted().appFontSize).toBe(13);
  });
});

describe('app font family', () => {
  it('writes a terminated, quoted stack', () => {
    // The old writer emitted `'JetBrains Mono, sans-serif` - unterminated, so the
    // browser dropped the whole declaration and kept the default face.
    const stack = appFontStack('JetBrains Mono');
    expect(stack.startsWith("'JetBrains Mono', ")).toBe(true);
    expect(stack.endsWith('sans-serif')).toBe(true);
    expect(appFontStack('DM Sans')).toBe("'DM Sans', -apple-system, BlinkMacSystemFont, sans-serif");
    // A hyphenated keyword must not be quoted into an unknown family name.
    expect(appFontStack('sans-serif')).toContain('-apple-system');
  });

  it('applies live and persists', () => {
    useStore.getState().setAppFontFamily('Instrument Serif');
    expect(rootStyle().getPropertyValue('--font-sans')).toBe(
      appFontStack('Instrument Serif'),
    );
    expect(persisted().appFontFamily).toBe('Instrument Serif');
  });

  it('a persisted family reaches the agent window too', async () => {
    useStore.getState().setAppFontFamily('Syne');
    await vi.waitFor(() => expect(emitToAgentMock).toHaveBeenCalled());
  });
});

describe('window zoom', () => {
  it('clamps to the range the control offers', () => {
    expect(clampAppZoom(0.1)).toBe(APP_ZOOM_MIN);
    expect(clampAppZoom(9)).toBe(APP_ZOOM_MAX);
    expect(clampAppZoom(1.25)).toBe(1.25);
  });

  it('writes BOTH halves of a zoom: the layout var and the magnification', () => {
    // `--app-zoom` alone only divides the root box (styles/base.css), which
    // clips the UI instead of scaling it - that is why the slider used to look
    // broken. The `zoom` property is the half that magnifies.
    useStore.getState().setAppZoom(1.25);
    expect(rootStyle().getPropertyValue('--app-zoom')).toBe('1.25');
    expect(rootStyle().zoom).toBe('1.25');
    useStore.getState().setAppZoom(1);
    expect(rootStyle().zoom).toBe('1');
  });

  it('is persisted', () => {
    useStore.getState().setAppZoom(0.9);
    expect(persisted().appZoom).toBe(0.9);
  });

  it('composes with text size rather than replacing it', () => {
    useStore.getState().setAppFontSize(15);
    useStore.getState().setAppZoom(1.5);
    expect(rootStyle().getPropertyValue('--font-size-base')).toBe('15px');
    expect(rootStyle().zoom).toBe('1.5');
  });
});

describe('terminal font size', () => {
  it('writes through to the field the terminal actually reads', () => {
    // features/terminal/TerminalInstance.tsx reads terminalSettings.font_size.
    // `terminalFontSize` on its own was a second, unread copy.
    useStore.getState().setTerminalFontSize(19);
    expect(useStore.getState().terminalSettings.font_size).toBe(19);
    expect(useStore.getState().terminalFontSize).toBe(19);
  });

  it('is independent of app text size and clamps to its own range', () => {
    useStore.getState().setAppFontSize(APP_FONT_SIZE_MAX);
    useStore.getState().setTerminalFontSize(4);
    expect(useStore.getState().terminalSettings.font_size).toBe(TERMINAL_FONT_SIZE_MIN);
    useStore.getState().setTerminalFontSize(999);
    expect(useStore.getState().terminalSettings.font_size).toBe(TERMINAL_FONT_SIZE_MAX);
    expect(useStore.getState().appFontSize).toBe(APP_FONT_SIZE_MAX);
  });

  it('both terminal fields persist', () => {
    useStore.getState().setTerminalFontSize(17);
    expect(persisted().terminalFontSize).toBe(17);
    expect((persisted().terminalSettings as { font_size: number }).font_size).toBe(17);
  });
});

describe('the DOM helpers used by the boot path', () => {
  it('applyAppFontSizeToDom re-clamps a value persisted under older bounds', () => {
    // 40px was reachable under the previous 18-30 range and 4px is below the
    // current floor. Both must be pulled into 9-22 rather than written out as
    // unrenderable, and 16px - once out of range - must now survive untouched.
    expect(applyAppFontSizeToDom(40)).toBe(APP_FONT_SIZE_MAX);
    expect(rootStyle().getPropertyValue('--font-size-base')).toBe(`${APP_FONT_SIZE_MAX}px`);
    expect(applyAppFontSizeToDom(4)).toBe(APP_FONT_SIZE_DEFAULT);
    expect(rootStyle().getPropertyValue('--font-size-base')).toBe(`${APP_FONT_SIZE_DEFAULT}px`);
    expect(applyAppFontSizeToDom(16)).toBe(16);
  });

  it('applyAppZoomToDom is safe at the default', () => {
    expect(applyAppZoomToDom(1)).toBe(1);
  });

  it('applyAppFontFamilyToDom tolerates a quoted name from a hand-edited config', () => {
    applyAppFontFamilyToDom("'DM Sans'");
    expect(rootStyle().getPropertyValue('--font-sans')).toBe(
      "'DM Sans', -apple-system, BlinkMacSystemFont, sans-serif",
    );
  });
});