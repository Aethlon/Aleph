/**
 * Contract for the one theme application service.
 *
 * Everything that paints a theme - both documents, the store's live re-apply
 * and the cross-document sync - goes through these functions, so the pins here
 * are: resolution of all 20 built-ins plus both custom slots, system mode,
 * first-paint no-transition, and a storage-event path that carries the theme
 * without rewriting the rest of `haru-storage`.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
    adoptPersistedTheme,
    applyTheme,
    nextTheme,
    planThemeApplication,
    readPersistedHaruState,
    readPersistedTheme,
    registerThemeStoreSync,
    resolveTheme,
    subscribeToThemeStorage,
    syncThemeStore,
    themeStatesEqual,
    THEME_STORAGE_KEY,
    type PersistedThemeState,
} from '../service';
import {
    CUSTOM_THEME_TOKENS,
    THEMES,
    clearCustomTheme,
} from '../themes';

function resetDocument() {
    const root = document.documentElement;
    root.className = '';
    root.removeAttribute('style');
    root.removeAttribute('data-theme-mode');
    clearCustomTheme();
}

function seed(state: Record<string, unknown>, version = 10) {
    localStorage.setItem(THEME_STORAGE_KEY, JSON.stringify({ state, version }));
}

function themeClasses(): string[] {
    return Array.from(document.documentElement.classList).filter((c) => c.startsWith('theme-'));
}

/** jsdom normalises inline colours to rgb(); compare in the same form. */
function cssColor(value: string): string {
    const probe = document.createElement('div');
    probe.style.color = value;
    return probe.style.color;
}

beforeEach(() => {
    localStorage.clear();
    resetDocument();
});

describe('resolveTheme', () => {
    it('resolves every built-in id in its own mode', () => {
        for (const theme of THEMES) {
            const state: PersistedThemeState =
                theme.mode === 'dark'
                    ? { themeMode: 'dark', darkThemeId: theme.id }
                    : { themeMode: 'light', lightThemeId: theme.id };
            const resolved = resolveTheme(state, false);
            expect(resolved.themeId, theme.id).toBe(theme.id);
            expect(resolved.mode, theme.id).toBe(theme.mode);
        }
    });

    it('resolves system mode from the OS preference', () => {
        const state: PersistedThemeState = {
            themeMode: 'system',
            darkThemeId: 'nord',
            lightThemeId: 'sand',
        };
        expect(resolveTheme(state, true)).toMatchObject({ modeSetting: 'system', mode: 'dark', themeId: 'nord' });
        expect(resolveTheme(state, false)).toMatchObject({ modeSetting: 'system', mode: 'light', themeId: 'sand' });
    });

    it('resolves both custom slots, including a legacy string map', () => {
        const dark = resolveTheme(
            { themeMode: 'dark', darkThemeId: 'custom-dark', customDarkTheme: { accent: '#ff0000' } },
            true,
        );
        expect(dark).toMatchObject({ themeId: 'custom-dark', mode: 'dark' });
        expect(dark.customTheme).toMatchObject({ accent: '#ff0000' });

        const light = resolveTheme(
            { themeMode: 'light', lightThemeId: 'custom-light', customLightTheme: '{"accent":"#00ff00"}' },
            false,
        );
        expect(light).toMatchObject({ themeId: 'custom-light', mode: 'light' });
        expect(light.customTheme).toMatchObject({ accent: '#00ff00' });
    });

    it('falls back to the mode default when a custom slot is empty', () => {
        expect(resolveTheme({ themeMode: 'dark', darkThemeId: 'custom-dark' }, true).themeId).toBe('crew');
        expect(resolveTheme({ themeMode: 'light', lightThemeId: 'custom-light' }, false).themeId).toBe('light');
    });
});

describe('applyTheme', () => {
    it('writes the theme class, mode attribute, color-scheme and surface', () => {
        const applied = applyTheme(
            document,
            { themeMode: 'light', lightThemeId: 'sand' },
            { systemDark: false },
        );
        const root = document.documentElement;
        const sand = THEMES.find((t) => t.id === 'sand')!;
        expect(applied.themeId).toBe('sand');
        expect(themeClasses()).toEqual(['theme-sand']);
        expect(root.getAttribute('data-theme-mode')).toBe('light');
        expect(root.style.colorScheme).toBe('light');
        expect(root.style.backgroundColor).toBe(cssColor(sand.c[0]));
        expect(root.style.color).toBe(cssColor(sand.c[4]));
    });

    it('adds the first-paint no-transition class without dropping other classes', () => {
        document.documentElement.classList.add('haru-marker');
        applyTheme(document, null);
        expect(document.documentElement.classList.contains('no-theme-transition')).toBe(true);
        expect(document.documentElement.classList.contains('haru-marker')).toBe(true);
    });

    it('never touches typography, zoom or density', () => {
        const root = document.documentElement;
        root.style.setProperty('--font-size-base', '17px');
        root.style.setProperty('--app-zoom', '1.25');
        applyTheme(document, { themeMode: 'dark', darkThemeId: 'nord' });
        expect(root.style.getPropertyValue('--font-size-base')).toBe('17px');
        expect(root.style.getPropertyValue('--app-zoom')).toBe('1.25');
    });

    it('writes every custom property, then removes them on a built-in switch', () => {
        applyTheme(
            document,
            { themeMode: 'light', lightThemeId: 'custom-light', customLightTheme: { accent: '#123456' } },
            { systemDark: false },
        );
        const root = document.documentElement;
        expect(themeClasses()).toEqual(['theme-custom-light']);
        expect(root.style.getPropertyValue('--accent')).toBe('#123456');
        for (const meta of CUSTOM_THEME_TOKENS) {
            expect(root.style.getPropertyValue(meta.cssVar), meta.cssVar).not.toBe('');
        }
        applyTheme(document, { themeMode: 'light', lightThemeId: 'light' }, { systemDark: false });
        for (const meta of CUSTOM_THEME_TOKENS) {
            expect(root.style.getPropertyValue(meta.cssVar), meta.cssVar).toBe('');
        }
        expect(themeClasses()).toEqual(['theme-light']);
    });

    it('replaces the previous theme class instead of stacking them', () => {
        applyTheme(document, { themeMode: 'dark', darkThemeId: 'dracula' });
        applyTheme(document, { themeMode: 'light', lightThemeId: 'github-light' }, { systemDark: false });
        expect(themeClasses()).toEqual(['theme-github-light']);
        expect(document.documentElement.getAttribute('data-theme-mode')).toBe('light');
    });

    it('plans exactly what it applies', () => {
        const plan = planThemeApplication({ themeMode: 'system', darkThemeId: 'midnight', lightThemeId: 'sand' }, true);
        const applied = applyTheme(
            document,
            { themeMode: 'system', darkThemeId: 'midnight', lightThemeId: 'sand' },
            { systemDark: true },
        );
        expect(applied).toEqual(plan);
    });
});

describe('nextTheme', () => {
    it('flips dark to light and back while keeping both slots', () => {
        const dark: PersistedThemeState = {
            themeMode: 'dark',
            theme: 'nord',
            darkThemeId: 'nord',
            lightThemeId: 'sand',
        };
        const light = nextTheme(dark);
        expect(light).toMatchObject({ themeMode: 'light', theme: 'light', darkThemeId: 'nord', lightThemeId: 'sand' });
        expect(nextTheme(light).themeMode).toBe('dark');
    });

    it('keeps the historical system-to-light behaviour', () => {
        expect(nextTheme({ themeMode: 'system' }).themeMode).toBe('light');
    });

    it('does not drop a persisted custom theme', () => {
        const next = nextTheme({ themeMode: 'dark', customDarkTheme: { accent: '#fff' } });
        expect(next.customDarkTheme).toEqual({ accent: '#fff' });
    });
});

describe('persisted theme', () => {
    it('reads only the theme keys and leaves the rest of the blob alone', () => {
        seed({
            themeMode: 'system',
            darkThemeId: 'nord',
            lightThemeId: 'sand',
            appFontSize: 19,
            currentDir: 'C:/work',
        });
        expect(readPersistedTheme()).toEqual({
            themeMode: 'system',
            darkThemeId: 'nord',
            lightThemeId: 'sand',
        });
        expect((readPersistedHaruState() as Record<string, unknown>).appFontSize).toBe(19);
        expect(localStorage.getItem(THEME_STORAGE_KEY)).toContain('C:/work');
    });

    it('survives a reload: persist, read, apply writes the same DOM again', () => {
        seed({ themeMode: 'light', lightThemeId: 'solarized-light' });
        const first = applyTheme(document, readPersistedTheme(), { systemDark: false });
        const firstClass = document.documentElement.className;
        resetDocument();
        const second = applyTheme(document, readPersistedTheme(), { systemDark: false });
        expect(second.themeId).toBe(first.themeId);
        expect(document.documentElement.className).toBe(firstClass);
    });

    it('returns null for a missing or corrupt blob instead of throwing', () => {
        expect(readPersistedTheme()).toBeNull();
        localStorage.setItem(THEME_STORAGE_KEY, '{not json');
        expect(readPersistedTheme()).toBeNull();
        expect(readPersistedHaruState()).toBeNull();
    });
});

describe('storage-event sync', () => {
    it('delivers theme state for haru-storage events only', () => {
        const seen: PersistedThemeState[] = [];
        const unsubscribe = subscribeToThemeStorage((theme) => seen.push(theme));
        window.dispatchEvent(new StorageEvent('storage', {
            key: THEME_STORAGE_KEY,
            newValue: JSON.stringify({ state: { themeMode: 'light', lightThemeId: 'sand' } }),
        }));
        window.dispatchEvent(new StorageEvent('storage', { key: 'another-key', newValue: '{}' }));
        window.dispatchEvent(new StorageEvent('storage', { key: THEME_STORAGE_KEY, newValue: null }));
        expect(seen).toEqual([{ themeMode: 'light', lightThemeId: 'sand' }]);
        unsubscribe();
        window.dispatchEvent(new StorageEvent('storage', {
            key: THEME_STORAGE_KEY,
            newValue: JSON.stringify({ state: { themeMode: 'dark' } }),
        }));
        expect(seen).toHaveLength(1);
    });

    it('adopts only theme fields into a store-shaped patch', () => {
        expect(adoptPersistedTheme({
            themeMode: 'system',
            darkThemeId: 'nord',
            customDarkTheme: '{"accent":"#fff"}',
            theme: 'nord',
        })).toEqual({
            theme: 'nord',
            themeMode: 'system',
            darkThemeId: 'nord',
            customDarkTheme: { accent: '#fff' },
        });
    });

    it('compares theme state structurally, so a re-parsed custom map is equal', () => {
        expect(themeStatesEqual(
            { themeMode: 'dark', customDarkTheme: { accent: '#fff' } },
            { themeMode: 'dark', customDarkTheme: { accent: '#fff' } },
        )).toBe(true);
        expect(themeStatesEqual({ themeMode: 'dark' }, { themeMode: 'light' })).toBe(false);
    });

    it('routes re-reads through the registered store sync', () => {
        const sync = vi.fn();
        registerThemeStoreSync(sync);
        syncThemeStore({ themeMode: 'light' });
        expect(sync).toHaveBeenCalledWith({ themeMode: 'light' });
        registerThemeStoreSync(null);
        syncThemeStore({ themeMode: 'dark' });
        expect(sync).toHaveBeenCalledTimes(1);
    });
});
