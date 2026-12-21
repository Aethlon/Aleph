import {
    CUSTOM_THEME_DEFAULTS,
    THEMES,
    applyCustomTheme,
    clearCustomTheme,
    coerceCustomTheme,
    completeCustomTheme,
    customThemeProperties,
    replaceThemeClass,
    resolveEffectiveTheme,
    type CustomTheme,
    type ThemeStateLike,
} from './themes';
import { applyThemeMode, type ThemeMode } from '../../packages/ui/themes/mode';

/**
 * The one theme application service.
 *
 * Everything that decides what a theme looks like on screen goes through this
 * module: the IDE boot in `main.tsx`, the agent/Vanta documents, the Zustand
 * store's live re-apply, and the cross-document sync. It deliberately has no
 * React and no Tauri imports, so it can run before either exists and is cheap
 * to unit test.
 *
 * Authority stays in the persisted `haru-storage` store; this module only
 * resolves that state and writes the resulting DOM. `haru-storage`'s schema is
 * read, never rewritten: `theme`, `themeMode`, `darkThemeId`, `lightThemeId`,
 * `customDarkTheme`, `customLightTheme` keep their historical shapes.
 */

export const THEME_STORAGE_KEY = 'haru-storage';
export const NO_THEME_TRANSITION_CLASS = 'no-theme-transition';

/** The six persisted fields that decide what is on screen. */
export const THEME_STATE_KEYS = [
    'theme',
    'themeMode',
    'darkThemeId',
    'lightThemeId',
    'customDarkTheme',
    'customLightTheme',
] as const;

export type ThemeModeSetting = 'dark' | 'light' | 'system';

/** The persisted theme subset. Extra `haru-storage` fields are ignored. */
export interface PersistedThemeState extends ThemeStateLike {
    themeMode?: ThemeModeSetting | string;
    darkThemeId?: string;
    lightThemeId?: string;
    customDarkTheme?: CustomTheme | string | null;
    customLightTheme?: CustomTheme | string | null;
    theme?: string;
}

/** What a given persisted state resolves to right now. */
export interface ResolvedThemeState {
    /** The user's choice: dark, light or follow the OS. */
    modeSetting: ThemeModeSetting;
    /** The mode actually on screen after resolving `system`. */
    mode: ThemeMode;
    /** Built-in id or the `custom-dark` / `custom-light` slot id. */
    themeId: string;
    /** Complete custom token map when a custom slot is active. */
    customTheme: CustomTheme | null;
}

/** The complete DOM application of a theme, computed before it is written. */
export interface ThemeApplication extends ResolvedThemeState {
    /** The single `theme-*` class the document element should carry. */
    themeClass: string;
    colorScheme: ThemeMode;
    /** Inline custom properties for a custom theme (empty for a built-in). */
    customProperties: Record<string, string>;
    backgroundColor: string;
    textColor: string;
    /** First paint must not animate the ~18 registered :root properties. */
    noTransition: boolean;
}

/** The store-shaped patch adopted from another document. */
export interface StoreThemeState {
    theme?: string;
    themeMode?: ThemeModeSetting;
    darkThemeId?: string;
    lightThemeId?: string;
    customDarkTheme?: CustomTheme | null;
    customLightTheme?: CustomTheme | null;
}

export interface ApplyThemeOptions {
    /** Override the OS preference (tests, or a caller that already knows it). */
    systemDark?: boolean;
    /** Set false only when a caller deliberately wants transitions. */
    noTransition?: boolean;
}

export interface ThemeStorageOptions {
    /** Window to listen on. Defaults to the current one. */
    target?: Window;
    /** Storage key. Defaults to `haru-storage`. */
    key?: string;
}

export function normalizeThemeMode(value: unknown): ThemeModeSetting {
    return value === 'light' || value === 'system' ? value : 'dark';
}

export function systemPrefersDark(view?: Window | null): boolean {
    const target = view ?? (typeof window === 'undefined' ? null : window);
    return typeof target?.matchMedia === 'function'
        ? target.matchMedia('(prefers-color-scheme: dark)').matches
        : true;
}

/**
 * Resolve `{mode, themeId, customTheme}` from the persisted shape.
 *
 * `systemDark` is an argument rather than a `matchMedia` read so resolution is
 * pure and both branches of system mode are testable.
 */
export function resolveTheme(
    state: PersistedThemeState | ThemeStateLike | null | undefined,
    systemDark: boolean,
): ResolvedThemeState {
    const resolved = resolveEffectiveTheme(state, systemDark);
    return {
        modeSetting: normalizeThemeMode(state?.themeMode),
        mode: resolved.mode,
        themeId: resolved.id,
        customTheme: resolved.custom,
    };
}

/** Compute the whole DOM application without touching a document. */
export function planThemeApplication(
    state: PersistedThemeState | ThemeStateLike | null | undefined,
    systemDark: boolean,
): ThemeApplication {
    const resolved = resolveTheme(state, systemDark);
    const swatch = THEMES.find((t) => t.id === resolved.themeId);
    const fallbacks = resolved.mode === 'dark' ? CUSTOM_THEME_DEFAULTS.dark : CUSTOM_THEME_DEFAULTS.light;
    const completeCustom = resolved.customTheme
        ? completeCustomTheme(resolved.customTheme, resolved.mode)
        : null;
    return {
        ...resolved,
        themeClass: resolved.customTheme
            ? resolved.mode === 'dark' ? 'theme-custom-dark' : 'theme-custom-light'
            : `theme-${resolved.themeId}`,
        colorScheme: resolved.mode,
        customProperties: resolved.customTheme
            ? customThemeProperties(resolved.customTheme, resolved.mode)
            : {},
        backgroundColor: completeCustom?.bgDeep ?? swatch?.c[0] ?? fallbacks.bgDeep,
        textColor: completeCustom?.textMain ?? swatch?.c[4] ?? fallbacks.textMain,
        noTransition: true,
    };
}

/**
 * Apply a theme to one document. This is the only function that writes theme
 * DOM, so the IDE, the ADE and the Vanta viewer cannot drift apart.
 */
export function applyTheme(
    target: Document,
    state: PersistedThemeState | ThemeStateLike | null | undefined,
    options: ApplyThemeOptions = {},
): ThemeApplication {
    const plan = planThemeApplication(
        state,
        options.systemDark ?? systemPrefersDark(target.defaultView),
    );
    const root = target.documentElement;

    // Suppress the :root transition before any property changes. The class is
    // part of the design (base.css) and intentionally survives later applies.
    if (options.noTransition !== false && plan.noTransition) {
        root.classList.add(NO_THEME_TRANSITION_CLASS);
    }

    if (plan.customTheme) {
        applyCustomTheme(plan.customTheme, plan.mode, undefined, root);
    } else {
        clearCustomTheme(root);
        replaceThemeClass(root, plan.themeClass);
    }

    root.style.colorScheme = plan.colorScheme;
    // Publish the mode for grouped light-only rules (tokens/themes.css) and
    // the shadcn/Tailwind bridge; the attribute is the stable contract.
    applyThemeMode(plan.mode, root);
    // Paint the window surface immediately, before the stylesheet settles.
    root.style.backgroundColor = plan.backgroundColor;
    root.style.color = plan.textColor;

    return plan;
}

export interface NextThemeState extends PersistedThemeState {
    themeMode: ThemeModeSetting;
}

/**
 * The next theme state for a dark/light toggle.
 *
 * Keeps the historical cycle semantics (system counts as its dark branch, the
 * legacy `theme` field mirrors the mode) and every other persisted field.
 */
export function nextTheme(state: ThemeStateLike | null | undefined): NextThemeState {
    const current = state?.themeMode === 'light' ? 'light' : 'dark';
    const next = current === 'dark' ? 'light' : 'dark';
    return { ...themeStateOf(state), themeMode: next, theme: next };
}

/** Copy only the persisted theme fields out of a larger state object. */
export function themeStateOf(state: ThemeStateLike | null | undefined): PersistedThemeState {
    if (!state) return {};
    const out: PersistedThemeState = {};
    for (const key of THEME_STATE_KEYS) {
        const value = state[key];
        if (value !== undefined) (out as Record<string, unknown>)[key] = value;
    }
    return out;
}

function defaultStorage(): Storage | null {
    try {
        return typeof localStorage === 'undefined' ? null : localStorage;
    } catch {
        return null;
    }
}

/** The `state` half of the `haru-storage` blob, untouched. */
export function readPersistedHaruState(
    storage: Storage | null = defaultStorage(),
): Record<string, unknown> | null {
    if (!storage) return null;
    try {
        const raw = storage.getItem(THEME_STORAGE_KEY);
        if (!raw) return null;
        const parsed = JSON.parse(raw) as { state?: unknown };
        return parsed && typeof parsed === 'object' && parsed.state && typeof parsed.state === 'object'
            ? (parsed.state as Record<string, unknown>)
            : null;
    } catch {
        return null;
    }
}

/** Read the theme subset of the persisted blob (null when there is none). */
export function readPersistedTheme(
    storage: Storage | null = defaultStorage(),
): PersistedThemeState | null {
    const state = readPersistedHaruState(storage);
    if (!state) return null;
    const theme = themeStateOf(state as ThemeStateLike);
    return Object.keys(theme).length > 0 ? theme : null;
}

/** Theme state carried by a cross-document `storage` event, or null. */
export function themeStateFromStorageEvent(
    event: Pick<StorageEvent, 'key' | 'newValue'>,
): PersistedThemeState | null {
    if (event.key !== null && event.key !== THEME_STORAGE_KEY) return null;
    if (!event.newValue) return null;
    try {
        const parsed = JSON.parse(event.newValue) as { state?: unknown };
        if (!parsed || typeof parsed !== 'object' || !parsed.state || typeof parsed.state !== 'object') {
            return null;
        }
        return themeStateOf(parsed.state as ThemeStateLike);
    } catch {
        return null;
    }
}

/**
 * Follow `haru-storage` writes made by another document.
 *
 * Storage events never fire in the document that wrote, so a subscriber only
 * ever sees the other window's change. Returns an unsubscribe function.
 */
export function subscribeToThemeStorage(
    onChange: (theme: PersistedThemeState) => void,
    options: ThemeStorageOptions = {},
): () => void {
    const target = options.target ?? (typeof window === 'undefined' ? null : window);
    if (!target || typeof target.addEventListener !== 'function') return () => {};
    const key = options.key ?? THEME_STORAGE_KEY;
    const handler = (event: StorageEvent) => {
        if (event.key !== null && event.key !== key) return;
        const theme = themeStateFromStorageEvent(event);
        if (theme) onChange(theme);
    };
    target.addEventListener('storage', handler);
    return () => target.removeEventListener('storage', handler);
}

function sameThemeValue(a: unknown, b: unknown): boolean {
    if (a === b) return true;
    // A missing optional field and an explicit null are the same persisted
    // "nothing set" - zustand's partialize writes null for the custom slots.
    if ((a === null || a === undefined) && (b === null || b === undefined)) return true;
    if (a && b && typeof a === 'object' && typeof b === 'object') {
        try {
            return JSON.stringify(a) === JSON.stringify(b);
        } catch {
            return false;
        }
    }
    return false;
}

/** Structural equality over the six theme fields (custom maps included). */
export function themeStatesEqual(
    a: ThemeStateLike | null | undefined,
    b: ThemeStateLike | null | undefined,
): boolean {
    return THEME_STATE_KEYS.every((key) => sameThemeValue(a?.[key], b?.[key]));
}

/**
 * Turn the persisted subset into a patch a `haru-storage` store can adopt:
 * only defined fields, mode normalised and custom maps coerced through the
 * same schema the store's own migration uses.
 */
export function adoptPersistedTheme(theme: PersistedThemeState): StoreThemeState {
    const out: StoreThemeState = {};
    if (theme.theme !== undefined) out.theme = theme.theme;
    if (theme.themeMode !== undefined) out.themeMode = normalizeThemeMode(theme.themeMode);
    if (theme.darkThemeId !== undefined) out.darkThemeId = theme.darkThemeId;
    if (theme.lightThemeId !== undefined) out.lightThemeId = theme.lightThemeId;
    if (theme.customDarkTheme !== undefined) out.customDarkTheme = coerceCustomTheme(theme.customDarkTheme);
    if (theme.customLightTheme !== undefined) out.customLightTheme = coerceCustomTheme(theme.customLightTheme);
    return out;
}

/**
 * Store adoption bridge.
 *
 * The service cannot import the Zustand store (the store imports the
 * service), so the document that owns a store registers how to adopt a theme
 * here. Every re-read path - storage events and the cross-window broadcast -
 * goes through one adoption function instead of each caller writing its own.
 */
export type ThemeStoreSync = (theme: PersistedThemeState) => void;

let themeStoreSync: ThemeStoreSync | null = null;

export function registerThemeStoreSync(sync: ThemeStoreSync | null): void {
    themeStoreSync = sync;
}

export function syncThemeStore(theme: PersistedThemeState): void {
    themeStoreSync?.(theme);
}
