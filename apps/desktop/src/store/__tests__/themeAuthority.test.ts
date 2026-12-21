/**
 * One theme authority, one writer.
 *
 * The ADE used to flip `themeMode`/`theme` straight in localStorage, so the IDE
 * store kept its stale copy and the next IDE write clobbered the ADE's choice.
 * These pins: a cycle goes through the store, the other document rehydrates the
 * same blob, and a storage event adopts the theme without rewriting the rest.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({
    invokeMock: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { useStore } from '../index';
import { THEME_STORAGE_KEY } from '../../lib/theme/service';
import { applyHaruTheme, cycleTheme } from '../../agent-window/theme';

function persisted(): Record<string, unknown> {
    const raw = localStorage.getItem(THEME_STORAGE_KEY);
    return raw ? ((JSON.parse(raw) as { state?: Record<string, unknown> }).state ?? {}) : {};
}

function resetDocument() {
    const root = document.documentElement;
    root.className = '';
    root.removeAttribute('style');
    root.removeAttribute('data-theme-mode');
}

beforeEach(() => {
    localStorage.clear();
    resetDocument();
    useStore.setState({
        themeMode: 'dark',
        theme: 'dark',
        darkThemeId: 'dark',
        lightThemeId: 'light',
        customDarkTheme: null,
        customLightTheme: null,
    });
});

describe('one theme authority', () => {
    it('cycles in the ADE through the store, not through raw localStorage', async () => {
        const applied = await cycleTheme();
        expect(applied.mode).toBe('light');
        expect(useStore.getState().themeMode).toBe('light');
        expect(persisted().themeMode).toBe('light');
    });

    it('the IDE rehydrates the state the ADE persisted', async () => {
        await cycleTheme();
        const blob = localStorage.getItem(THEME_STORAGE_KEY);
        expect(blob).toBeTruthy();

        // The IDE is its own document with its own store instance: drop the
        // in-memory copy, keep the shared blob, hydrate again.
        useStore.setState({ themeMode: 'dark', theme: 'dark' });
        localStorage.setItem(THEME_STORAGE_KEY, blob as string);
        await useStore.persist.rehydrate();

        expect(useStore.getState().themeMode).toBe('light');
        expect(useStore.getState().theme).toBe('light');
    });

    it('a storage event from the other document updates store and DOM', () => {
        useStore.setState({ themeMode: 'dark', theme: 'dark' });
        const blob = JSON.stringify({
            state: {
                themeMode: 'light',
                theme: 'light',
                darkThemeId: 'nord',
                lightThemeId: 'sand',
                customDarkTheme: null,
                customLightTheme: null,
            },
            version: 10,
        });
        window.dispatchEvent(new StorageEvent('storage', { key: THEME_STORAGE_KEY, newValue: blob }));

        expect(useStore.getState().themeMode).toBe('light');
        expect(useStore.getState().darkThemeId).toBe('nord');
        expect(useStore.getState().lightThemeId).toBe('sand');
        expect(document.documentElement.getAttribute('data-theme-mode')).toBe('light');
        expect(document.documentElement.classList.contains('theme-sand')).toBe(true);
    });

    it('ignores the echo of a theme it already has (no write-back loop)', () => {
        useStore.setState({ themeMode: 'light', theme: 'light' });
        const before = localStorage.getItem(THEME_STORAGE_KEY);
        const blob = JSON.stringify({
            state: {
                themeMode: 'light',
                theme: 'light',
                darkThemeId: useStore.getState().darkThemeId,
                lightThemeId: useStore.getState().lightThemeId,
                customDarkTheme: null,
                customLightTheme: null,
            },
            version: 10,
        });
        window.dispatchEvent(new StorageEvent('storage', { key: THEME_STORAGE_KEY, newValue: blob }));
        expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe(before);
    });

    it('applyHaruTheme and the store use the same service writer', () => {
        const applied = applyHaruTheme({
            themeMode: 'light',
            lightThemeId: 'github-light',
            appFontSize: 15,
            appZoom: 1,
        });
        expect(applied.id).toBe('github-light');
        expect(document.documentElement.classList.contains('theme-github-light')).toBe(true);
        expect(document.documentElement.getAttribute('data-theme-mode')).toBe('light');
        expect(document.documentElement.style.colorScheme).toBe('light');
    });
});
