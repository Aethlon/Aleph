import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import { useStore } from '../../store';
import {
    applyCustomTheme,
    completeCustomTheme,
    coerceCustomTheme,
    setCustomThemeAppearance,
    THEMES,
    type CustomTheme,
    type CustomThemeMode,
} from './themes';
import {
    cloneCustomThemeDocument,
    CUSTOM_THEME_SCHEMA_VERSION,
    newCustomThemeId,
    resolveCustomTheme,
    type CustomThemeDocument,
} from './schema';

/**
 * The custom theme library.
 *
 * Kept in its own persisted store rather than the main app blob for the same
 * reason `lib/editor/editorSettings.ts` is: the main blob is versioned with a
 * migration chain, and a theme library is purely additive. The *effective*
 * custom theme still flows through the main store (`customDarkTheme` /
 * `customLightTheme` plus the `custom-dark` / `custom-light` slot ids), because
 * that is the only channel `main.tsx` and the agent window read at boot - both
 * outside this feature's ownership. Nothing here decides what is on screen by
 * itself; it writes into that channel and lets the store apply it.
 */
export const CUSTOM_THEME_LIBRARY_KEY = 'haru-custom-theme-library';

export function customThemeSlotId(mode: CustomThemeMode): string {
    return mode === 'dark' ? 'custom-dark' : 'custom-light';
}

export interface CustomThemeLibraryState {
    documents: CustomThemeDocument[];
    /** Document id driving each mode's custom slot. */
    active: Record<CustomThemeMode, string | null>;
    saveDocument: (document: CustomThemeDocument) => void;
    removeDocument: (id: string) => void;
    setActive: (mode: CustomThemeMode, id: string | null) => void;
}

function isSlotActive(mode: CustomThemeMode): boolean {
    const store = useStore.getState();
    const slot = customThemeSlotId(mode);
    return mode === 'dark' ? store.darkThemeId === slot : store.lightThemeId === slot;
}

/**
 * Push a document's resolved tokens into the store slot that actually drives
 * the DOM. Written through `setCustomTheme` so the same persist path
 * (localStorage + the backend config) runs as for every other theme change.
 */
export function applyCustomThemeToStore(document: CustomThemeDocument): void {
    const tokens = resolveCustomTheme(document);
    setCustomThemeAppearance(document.mode, document.appearance);
    useStore.getState().setCustomTheme(document.mode, tokens);
    // `applyEffectiveTheme` re-applies with two arguments, so the contrast
    // overlay it has no knowledge of has to be put back on top.
    if (document.appearance === 'contrast') applyCustomTheme(tokens, document.mode, 'contrast');
}

export const useCustomThemeLibrary = create<CustomThemeLibraryState>()(
    persist(
        (set, get) => ({
            documents: [],
            active: { dark: null, light: null },

            saveDocument: (document) => {
                const next = cloneCustomThemeDocument(document);
                const documents = [...get().documents.filter((d) => d.id !== next.id), next];
                set({ documents, active: { ...get().active, [next.mode]: next.id } });
                // Editing a theme that is not the one on screen must not switch
                // the app to it; only a live slot is re-applied.
                if (isSlotActive(next.mode)) applyCustomThemeToStore(next);
            },

            removeDocument: (id) => {
                const state = get();
                const target = state.documents.find((d) => d.id === id);
                if (!target) return;
                const active = { ...state.active };
                if (active[target.mode] === id) active[target.mode] = null;
                set({ documents: state.documents.filter((d) => d.id !== id), active });
                if (isSlotActive(target.mode)) {
                    const store = useStore.getState();
                    store.clearCustomTheme(target.mode);
                    if (target.mode === 'dark') store.setDarkTheme('dark');
                    else store.setLightTheme('light');
                }
            },

            setActive: (mode, id) => {
                if (!id) {
                    const store = useStore.getState();
                    if (mode === 'dark') store.setDarkTheme('dark');
                    else store.setLightTheme('light');
                    store.clearCustomTheme(mode);
                    set({ active: { ...get().active, [mode]: null } });
                    return;
                }
                const document = get().documents.find((d) => d.id === id);
                if (!document) return;
                set({ active: { ...get().active, [mode]: id } });
                applyCustomThemeToStore(document);
                if (mode === 'dark') useStore.getState().setDarkTheme('custom-dark');
                else useStore.getState().setLightTheme('custom-light');
            },
        }),
        {
            name: CUSTOM_THEME_LIBRARY_KEY,
            partialize: (s) => ({ documents: s.documents, active: s.active }),
        },
    ),
);

export function activeDocumentFor(
    state: Pick<CustomThemeLibraryState, 'documents' | 'active'>,
    mode: CustomThemeMode,
): CustomThemeDocument | null {
    const id = state.active[mode];
    if (!id) return null;
    return state.documents.find((d) => d.id === id) ?? null;
}

export function customThemeDocumentsForMode(
    state: Pick<CustomThemeLibraryState, 'documents'>,
    mode: CustomThemeMode,
): CustomThemeDocument[] {
    return state.documents.filter((d) => d.mode === mode);
}

/**
 * Adopt a custom theme that predates the library - the flat token map the
 * settings tab used to write straight into the main store. Without this an
 * upgrading user would have the custom theme applied and no document to edit,
 * export or import alongside.
 */
export function adoptLegacyCustomThemes(): void {
    const store = useStore.getState();
    const library = useCustomThemeLibrary.getState();
    for (const mode of ['dark', 'light'] as const) {
        if (!isSlotActive(mode)) continue;
        if (activeDocumentFor(library, mode)) continue;
        const stored: CustomTheme | null =
            mode === 'dark' ? coerceCustomTheme(store.customDarkTheme) : coerceCustomTheme(store.customLightTheme);
        if (!stored) continue;
        const builtin = defaultBuiltinForMode(mode);
        library.saveDocument({
            id: newCustomThemeId(),
            version: CUSTOM_THEME_SCHEMA_VERSION,
            name: mode === 'dark' ? 'My dark theme' : 'My light theme',
            mode,
            appearance: 'base',
            base: builtin,
            tokens: completeCustomTheme(stored, mode),
        });
    }
}

function defaultBuiltinForMode(mode: CustomThemeMode): string {
    return THEMES.find((t) => t.mode === mode)?.id ?? (mode === 'dark' ? 'dark' : 'light');
}

/**
 * Re-apply the appearance of whichever custom theme is on screen.
 *
 * `main.tsx` writes the persisted token map before the first render, but it has
 * no way to read the document's `appearance` field (that lives in this store),
 * so a high-contrast theme boots as base until something asks for it. The theme
 * picker and the Appearance tab both call this on mount.
 */
export function syncCustomThemeAppearance(): void {
    const library = useCustomThemeLibrary.getState();
    const store = useStore.getState();
    for (const mode of ['dark', 'light'] as const) {
        if (!isSlotActive(mode)) continue;
        const document = activeDocumentFor(library, mode);
        if (!document) continue;
        const stored: CustomTheme | null =
            mode === 'dark' ? coerceCustomTheme(store.customDarkTheme) : coerceCustomTheme(store.customLightTheme);
        const tokens = completeCustomTheme(stored, mode);
        setCustomThemeAppearance(mode, document.appearance);
        applyCustomTheme(tokens, mode, document.appearance);
    }
}
