import { StateCreator } from 'zustand';
import { invoke } from '../lib/transport';
import { HaruStore, UiSlice } from './types';
import {
    isDarkTheme,
} from '../lib/theme/themes';
import { applyTheme, resolveTheme } from '../lib/theme/service';

/* --- Bounds for the three size controls -----------------------------------
   `--font-3xs` is exactly the base, so the base IS the app-wide text minimum
   and the slider is a single knob for the whole interface. The bounds live
   here as well as in the settings UI: the setter is the single entry point
   (settings tab, onboarding, a future command), and a bound that only exists
   in one of them is a bound that can be walked around.
   ---------------------------------------------------------------------------- */

export const APP_FONT_SIZE_MIN = 13;
export const APP_FONT_SIZE_MAX = 22;
export const APP_FONT_SIZE_DEFAULT = 15;

/**
 * The app text floor before the scale moved to 9-22px. Not used to clamp
 * anything - it exists solely so the v8 persist migration can recognise a blob
 * written under the old bounds, where 18px meant "as small as this app goes"
 * rather than "near the top of the range".
 */
export const LEGACY_APP_FONT_SIZE_FLOOR = 18;
export const APP_ZOOM_MIN = 0.5;
export const APP_ZOOM_MAX = 2;
export const APP_ZOOM_RESET = 1;
export const TERMINAL_FONT_SIZE_MIN = 10;
export const TERMINAL_FONT_SIZE_MAX = 32;

/** Maximum rows in the visible notification stack. */
export const MAX_VISIBLE_NOTIFICATIONS = 4;

/**
 * Bounds a notification list to `max` rows, evicting the oldest rows first
 * but keeping errors while any non-error row can be evicted instead. Only
 * when every row is an error does the oldest error go, so the cap itself
 * always holds. Order of the survivors is preserved.
 */
export function boundNotificationList<T extends { type: string }>(
    list: readonly T[],
    max: number = MAX_VISIBLE_NOTIFICATIONS,
): T[] {
    const bounded = [...list];
    while (bounded.length > max) {
        const evictIndex = bounded.findIndex((entry) => entry.type !== 'error');
        bounded.splice(evictIndex === -1 ? 0 : evictIndex, 1);
    }
    return bounded;
}

export function clampAppFontSize(size: number): number {
    if (!Number.isFinite(size)) return APP_FONT_SIZE_DEFAULT;
    // Values below the readable floor are treated as an old/out-of-range
    // preference rather than silently pinned to the smallest possible text.
    if (size < APP_FONT_SIZE_MIN) return APP_FONT_SIZE_DEFAULT;
    return Math.round(Math.min(APP_FONT_SIZE_MAX, size));
}

export function clampAppZoom(zoom: number): number {
    if (!Number.isFinite(zoom)) return APP_ZOOM_RESET;
    return Math.round(Math.min(APP_ZOOM_MAX, Math.max(APP_ZOOM_MIN, zoom)) * 100) / 100;
}

/**
 * The font stack written to `--font-sans`.
 *
 * Quoted family name plus the platform fallbacks: an unquoted name with a space
 * is not a valid CSS family, and the old writer left the stack unterminated, so
 * every family other than the default silently fell back to the browser default.
 */
export function appFontStack(font: string): string {
    const name = (font || '').trim().replace(/^['"]|['"]$/g, '');
    const families = name
        .split(',')
        .map((f) => f.trim())
        .filter(Boolean);
    return [...families, '-apple-system', 'BlinkMacSystemFont', 'sans-serif']
        .map((f) => (/^[A-Za-z-]+$/.test(f) ? f : `'${f}'`))
        .join(', ');
}

/** Write the app text size onto `<html>`. Used by the setter and by the boot path. */
export function applyAppFontSizeToDom(size: number): number {
    const clamped = clampAppFontSize(size);
    if (typeof document !== 'undefined') {
        document.documentElement.style.setProperty('--font-size-base', `${clamped}px`);
        document.documentElement.style.fontSize = `${clamped}px`;
    }
    return clamped;
}

/** Write the app font family onto `<html>`. */
export function applyAppFontFamilyToDom(font: string): void {
    if (typeof document === 'undefined') return;
    document.documentElement.style.setProperty('--font-sans', appFontStack(font));
}

/**
 * Write the window zoom onto `<html>`.
 *
 * `--app-zoom` alone is NOT a zoom: `styles/base.css` only uses it to shrink the
 * root box (`width: calc(100vw / var(--app-zoom))`), so setting it clips the UI
 * instead of magnifying it - which is why the slider used to do nothing visible.
 * The `zoom` property is the magnification half; together they compose the way a
 * browser's own zoom does (layout box divided by z, painted at z), so the two
 * do not fight each other and either one alone is wrong.
 */
export function applyAppZoomToDom(zoom: number): number {
    const clamped = clampAppZoom(zoom);
    if (typeof document !== 'undefined') {
        const root = document.documentElement.style;
        root.setProperty('--app-zoom', String(clamped));
        root.zoom = String(clamped);
    }
    return clamped;
}

/**
 * The agent window is a second webview with its own document: it re-applies
 * typography from this same persisted blob (`agent-window/theme.ts`), but only
 * when it is told to. `themeChanged` is the existing cross-window event for
 * exactly this, and the sender has persisted before we emit, so the receiver's
 * re-read sees the new value. Emits are queued by windowAgent until the agent
 * window announces readiness, so an unopened window costs nothing.
 */
function broadcastTypographyToAgentWindow(): void {
    void import('../lib/windowAgent').then(({ XW_EVENTS, emitToAgentWindow }) =>
        emitToAgentWindow(XW_EVENTS.themeChanged, { source: 'ui-settings' }),
    ).catch((e) => console.error('[haru] could not broadcast typography to the agent window', e));
}

let systemThemeCleanup: (() => void) | null = null;

function syncSystemThemeListener(enabled: boolean, onChange: () => void) {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    if (enabled) {
        if (systemThemeCleanup) return;
        const mql = window.matchMedia('(prefers-color-scheme: dark)');
        const handler = () => onChange();
        mql.addEventListener('change', handler);
        systemThemeCleanup = () => mql.removeEventListener('change', handler);
    } else if (systemThemeCleanup) {
        systemThemeCleanup();
        systemThemeCleanup = null;
    }
}

const isSystemDark = () =>
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
        ? window.matchMedia('(prefers-color-scheme: dark)').matches
        : true;

const isModeEffective = (themeMode: 'light' | 'dark' | 'system', mode: 'dark' | 'light') => {
    if (themeMode === mode) return true;
    if (themeMode === 'system') return isSystemDark() === (mode === 'dark');
    return false;
};

export const createUiSlice: StateCreator<
    HaruStore,
    [['zustand/persist', unknown]],
    [],
    UiSlice
> = (set, get) => ({
    theme: 'dark',
    themeMode: 'dark',
    darkThemeId: 'crew',
    lightThemeId: 'opencode-light',
    customDarkTheme: null,
    customLightTheme: null,
    notifications: [],
    updateAvailable: null,
    dismissedUpdateVersion: null,
    forceUpdateVersion: null,
    setUpdateAvailable: (info) => set({ updateAvailable: info }),
    dismissUpdate: () => {
        const info = get().updateAvailable;
        if (info) {
            set({ updateAvailable: null, dismissedUpdateVersion: info.version });
        }
    },
    setForceUpdateVersion: (version) => set({ forceUpdateVersion: version }),
    terminalAnimatedBg: 'nebula',
    setTerminalAnimatedBg: (bg) => set({ terminalAnimatedBg: bg }),
    terminalBgImage: null,
    terminalBgImageOpacity: 0.15,
    setTerminalBgImage: (img) => set({ terminalBgImage: img }),
    setTerminalBgImageOpacity: (opacity) => set({ terminalBgImageOpacity: opacity }),
    terminalColorScheme: 'default',
    setTerminalColorScheme: (scheme) => set({ terminalColorScheme: scheme }),
    crtEffect: false,
    setCrtEffect: (flag) => set({ crtEffect: flag }),
    frameRate: 16,
    setFrameRate: (rate) => set({ frameRate: rate }),
    animationsSpeed: 'crazy',
    setAnimationsSpeed: (speed) => set({ animationsSpeed: speed }),
    terminalFontSize: 16,
    // Mirror of `terminalSettings.font_size`, which is what the terminal
    // actually reads (features/terminal/TerminalInstance.tsx). The setter writes
    // through to it, so the two cannot disagree - the mirror alone used to be a
    // setting nothing consumed, which is why the Appearance slider did nothing.
    setTerminalFontSize: (size) => {
        const clamped = Math.round(
            Math.min(TERMINAL_FONT_SIZE_MAX, Math.max(TERMINAL_FONT_SIZE_MIN, Number.isFinite(size) ? size : TERMINAL_FONT_SIZE_MIN)),
        );
        get().setTerminalSettings({ font_size: clamped });
        set({ terminalFontSize: clamped });
    },
    appFontSize: APP_FONT_SIZE_DEFAULT,
    setAppFontSize: (size) => {
        // State first: zustand's persist writes localStorage synchronously, and
        // the agent window re-reads that blob when it gets the event below.
        set({ appFontSize: clampAppFontSize(size) });
        applyAppFontSizeToDom(size);
        broadcastTypographyToAgentWindow();
    },
    appFontFamily: 'Inter',
    setAppFontFamily: (font) => {
        set({ appFontFamily: font });
        applyAppFontFamilyToDom(font);
        broadcastTypographyToAgentWindow();
    },
    appZoom: APP_ZOOM_RESET,
    setAppZoom: (zoom) => {
        set({ appZoom: clampAppZoom(zoom) });
        applyAppZoomToDom(zoom);
    },
    setThemeMode: (mode) => {
        set({ themeMode: mode });
        invoke('set_config', { key: 'theme_mode', value: mode }).catch(console.error);
        get().applyEffectiveTheme();
    },
    setDarkTheme: (id) => {
        set({ darkThemeId: id });
        invoke('set_config', { key: 'dark_theme', value: id }).catch(console.error);
        if (isModeEffective(get().themeMode, 'dark')) get().applyEffectiveTheme();
    },
    setLightTheme: (id) => {
        set({ lightThemeId: id });
        invoke('set_config', { key: 'light_theme', value: id }).catch(console.error);
        if (isModeEffective(get().themeMode, 'light')) get().applyEffectiveTheme();
    },
    setCustomTheme: (mode, tokens) => {
        if (mode === 'dark') set({ customDarkTheme: tokens });
        else set({ customLightTheme: tokens });
        invoke('set_config', {
            key: mode === 'dark' ? 'custom_dark_theme' : 'custom_light_theme',
            value: JSON.stringify(tokens),
        }).catch(console.error);
        if (isModeEffective(get().themeMode, mode)) get().applyEffectiveTheme();
    },
    clearCustomTheme: (mode) => {
        if (mode === 'dark') set({ customDarkTheme: null });
        else set({ customLightTheme: null });
        invoke('set_config', {
            key: mode === 'dark' ? 'custom_dark_theme' : 'custom_light_theme',
            value: '',
        }).catch(console.error);
        if (isModeEffective(get().themeMode, mode)) get().applyEffectiveTheme();
    },
    applyEffectiveTheme: () => {
        const s = get();
        // Keep the OS-preference listener matched to the rehydrated mode - at
        // boot nothing else enables it, so system mode would otherwise only
        // follow the OS after the user touched the setting.
        syncSystemThemeListener(s.themeMode === 'system', () => get().applyEffectiveTheme());
        const applied = typeof document === 'undefined'
            ? resolveTheme(s, isSystemDark())
            : applyTheme(document, s, { systemDark: isSystemDark() });
        // Only write when the effective id actually moved: every set() is a
        // persist write, and a redundant one echoes to the other document.
        if (s.theme !== applied.themeId) set({ theme: applied.themeId });
    },
    setTheme: (theme) => {
        if (isDarkTheme(theme)) {
            get().setThemeMode('dark');
            get().setDarkTheme(theme);
        } else {
            get().setThemeMode('light');
            get().setLightTheme(theme);
        }
        invoke('set_config', { key: 'theme', value: theme }).catch(console.error);
    },
    addNotification: (message, type) => {
        // Collapse duplicates while one is already on screen: boot-time
        // producers (indexing, LSP, extension sync) can re-fire the same
        // failure repeatedly. Generic messages carry no stable identity -
        // "Saved" is a legitimate repeat once the first row is gone - so
        // this is a visible-stack collapse, not a persisted suppression.
        // Identity-keyed notifications (completion/recovery) use the
        // acknowledged ledger in lib/completionAlerts instead.
        if (get().notifications.some((n) => n.message === message && n.type === type)) return;
        const id = `${Date.now()}-${Math.random().toString(16).slice(2)}`;
        const expiresAt = Date.now() + 4000;
        set(state => ({
            // Bounded stack: a burst evicts the oldest rows, never errors
            // while a non-error row can make room (see boundNotificationList).
            notifications: boundNotificationList([
                ...state.notifications,
                { id, message, type, expiresAt },
            ]),
        }));
        setTimeout(() => get().removeNotification(id), 4000);
    },
    removeNotification: (id) => {
        set(state => ({
            notifications: state.notifications.filter(n => n.id !== id)
        }));
    },
});
