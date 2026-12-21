export interface ThemeEntry {
    id: string;
    label: string;
    mode: 'dark' | 'light';
    /**
     * Five representative colours, in the order a swatch row renders them:
     * window (`--bg-deep`), sidebar (`--bg-surface`), panel (`--bg-panel`),
     * accent, then body text (`--text-main`). `main.tsx` reads [0] and [4]
     * before first paint, so those two must stay the exact theme values.
     */
    c: [string, string, string, string, string];
}

/**
 * Built-in palettes. The ids are part of the persisted contract (`darkThemeId`,
 * `lightThemeId`, `theme`) - never rename one. Palette values live in
 * `styles/tokens.css`; this table is the picker's metadata and must mirror it.
 */
export const THEMES: ThemeEntry[] = [
    // HARU signatures
    { id: 'dark', label: 'Ashen', mode: 'dark', c: ['#0E1114','#171C21','#1D2329','#6FB897','#E8EDF2'] },
    { id: 'light', label: 'Porcelain', mode: 'light', c: ['#EEF1F3','#FCFCFB','#F1F3F4','#267A5C','#182027'] },
    { id: 'midnight', label: 'Midnight Blue', mode: 'dark', c: ['#0A0F1E','#151E33','#1B2740','#85ABFF','#E9EEFA'] },
    // Crew - warm hearth tones and a cobalt signal; the ADE's default.
    { id: 'crew', label: 'Crew', mode: 'dark', c: ['#0A0A0B','#141416','#18181B','#7C93FF','#F2F2F3'] },
    { id: 'sand', label: 'Warm Sand', mode: 'light', c: ['#F1EBDD','#FEFBF2','#F2ECDF','#8A5A2B','#241F17'] },
    // Dark
    { id: 'opencode-dark', label: 'Graphite', mode: 'dark', c: ['#08090A','#14171A','#1A1E22','#7DA2F7','#ECEEF0'] },
    { id: 'dracula', label: 'Dracula', mode: 'dark', c: ['#0B0D12','#161A24','#1D2230','#C39BF9','#F3F1FA'] },
    { id: 'nord', label: 'Nord', mode: 'dark', c: ['#101419','#1A2028','#20272F','#8FD0DF','#E9EEF4'] },
    { id: 'tokyo-night', label: 'Tokyo Night', mode: 'dark', c: ['#05070F','#101425','#161B31','#8DB4FF','#D5DCF7'] },
    { id: 'catppuccin', label: 'Catppuccin', mode: 'dark', c: ['#080810','#13131F','#191929','#D2ABFA','#D9DEF7'] },
    { id: 'obsidian', label: 'Obsidian', mode: 'dark', c: ['#000000','#0C0C10','#121217','#B27CF7','#F4F4F8'] },
    { id: 'rose-pine', label: 'Rose Pine', mode: 'dark', c: ['#08070E','#13111D','#191725','#CBA7ED','#EAE6F8'] },
    { id: 'github-dark', label: 'GitHub Dark', mode: 'dark', c: ['#010409','#0F141A','#151B22','#6CB6FF','#E6EDF3'] },
    // Light
    { id: 'opencode-light', label: 'Paper', mode: 'light', c: ['#F6F7F8','#FFFFFF','#F2F3F4','#2563EB','#15181B'] },
    { id: 'nord-light', label: 'Nord Light', mode: 'light', c: ['#E1E6EE','#F1F4F8','#E6EAF1','#3E6A95','#26303D'] },
    { id: 'solarized-light', label: 'Solarized', mode: 'light', c: ['#EAE3CE','#FBF6E6','#F0E9D6','#C22D76','#3D5259'] },
    { id: 'github-light', label: 'GitHub Light', mode: 'light', c: ['#EFF2F5','#FFFFFF','#EEF1F4','#0969DA','#1F2328'] },
    { id: 'catppuccin-latte', label: 'Catppuccin Latte', mode: 'light', c: ['#E4E7F0','#F4F5FA','#E8EBF3','#7A30D8','#3C4056'] },
    { id: 'tokyo-day', label: 'Tokyo Day', mode: 'light', c: ['#DDE0E8','#F1F2F6','#E2E5EC','#2E5AA8','#274690'] },
    { id: 'rose-pine-dawn', label: 'Rose Pine Dawn', mode: 'light', c: ['#EFE5DB','#FCF5ED','#F0E7DD','#755B8D','#4A4465'] },
    { id: 'gruvbox-light', label: 'Gruvbox', mode: 'light', c: ['#E4D5B2','#F7EFD9','#E9DDC0','#9C3300','#332F2B'] },
];

const THEME_BY_ID = new Map(THEMES.map((theme) => [theme.id, theme]));

/**
 * Built-in themes carry their mode as metadata; custom slots and unknown ids
 * fall back to the historical suffix rule (`-light`, `latte`, `day`, `dawn`).
 * A (previously) hand-maintained suffix list is exactly the kind of thing that
 * lets a new preset go missing from every light-mode guard.
 */
export function isDarkTheme(id: string): boolean {
    const builtin = THEME_BY_ID.get(id);
    if (builtin) return builtin.mode === 'dark';
    return !(
        id === 'light' ||
        id.endsWith('-light') ||
        id.endsWith('latte') ||
        id.endsWith('day') ||
        id.endsWith('dawn')
    );
}

export type CustomTheme = Record<string, string>;

/**
 * The colour a custom theme may author. A theme document is a file the user
 * shares, so the schema is a short fixed list rather than "any CSS property
 * wins" - a theme that can set `--dock-shadow` is a theme that can be written
 * to render the app unusable, and one the token ladder cannot derive from.
 */
export interface CustomThemeTokenMeta {
    key: string;
    cssVar: string;
    label: string;
    group: CustomThemeTokenGroup;
}

export type CustomThemeTokenGroup = 'surfaces' | 'text' | 'accent' | 'borders' | 'status';

export const CUSTOM_THEME_TOKEN_GROUP_LABELS: Record<CustomThemeTokenGroup, string> = {
    surfaces: 'Surfaces',
    text: 'Text',
    accent: 'Accent',
    borders: 'Borders',
    status: 'Status',
};

export const CUSTOM_THEME_TOKENS: CustomThemeTokenMeta[] = [
    { key: 'bgDeep', cssVar: '--bg-deep', label: 'Window (deep)', group: 'surfaces' },
    { key: 'bgBase', cssVar: '--bg-base', label: 'Editor (base)', group: 'surfaces' },
    { key: 'bgSurface', cssVar: '--bg-surface', label: 'Dock cards', group: 'surfaces' },
    { key: 'bgPanel', cssVar: '--bg-panel', label: 'Panels', group: 'surfaces' },
    { key: 'bgCard', cssVar: '--bg-card', label: 'Cards', group: 'surfaces' },
    { key: 'bgElevated', cssVar: '--bg-elevated', label: 'Menus and overlays', group: 'surfaces' },
    { key: 'textMain', cssVar: '--text-main', label: 'Text (main)', group: 'text' },
    { key: 'textMuted', cssVar: '--text-muted', label: 'Text (muted)', group: 'text' },
    { key: 'textTertiary', cssVar: '--text-tertiary', label: 'Text (tertiary)', group: 'text' },
    { key: 'textDim', cssVar: '--text-dim', label: 'Text (dim)', group: 'text' },
    { key: 'accent', cssVar: '--accent', label: 'Accent', group: 'accent' },
    { key: 'accentFg', cssVar: '--accent-fg', label: 'Text on accent', group: 'accent' },
    { key: 'accent2', cssVar: '--accent-2', label: 'Secondary accent', group: 'accent' },
    { key: 'border', cssVar: '--border', label: 'Border', group: 'borders' },
    { key: 'borderStrong', cssVar: '--border-strong', label: 'Border (strong)', group: 'borders' },
    { key: 'error', cssVar: '--error', label: 'Error', group: 'status' },
    { key: 'warning', cssVar: '--warning', label: 'Warning', group: 'status' },
    { key: 'success', cssVar: '--success', label: 'Success', group: 'status' },
    { key: 'info', cssVar: '--info', label: 'Info', group: 'status' },
];

export const CUSTOM_THEME_TOKEN_KEYS: readonly string[] = CUSTOM_THEME_TOKENS.map((t) => t.key);

/**
 * `tokens.css` derives the hover / active washes, the border-subtle ramp, the
 * lane ladder, the overlays and the syntax layer from the eight inline tokens
 * it documents. The extra inline properties below are only written for a
 * high-contrast custom theme, and are the ones no derivation can reach without
 * a stylesheet change - the derived ramp is replaced wholesale rather than
 * nudged, because "high contrast" that only lifts one border is not high
 * contrast.
 */
const CUSTOM_CONTRAST_PROPS: Record<string, string> = {
    '--border-subtle': 'color-mix(in srgb, var(--text-main) 20%, var(--bg-base))',
    '--border-accent': 'color-mix(in srgb, var(--accent) 60%, transparent)',
    '--overlay-hover': 'color-mix(in srgb, var(--text-main) 10%, transparent)',
    '--overlay-active': 'color-mix(in srgb, var(--text-main) 16%, transparent)',
    '--overlay-pressed': 'color-mix(in srgb, var(--text-main) 22%, transparent)',
    '--dock-ring': '0 0 0 1px color-mix(in srgb, var(--text-main) 30%, transparent)',
    '--kbd-chip-bg': 'color-mix(in srgb, var(--text-main) 16%, transparent)',
};

export const CUSTOM_THEME_DEFAULTS: { dark: CustomTheme; light: CustomTheme } = {
    dark: {
        bgDeep: '#0D0D0B',
        bgBase: '#141412',
        bgSurface: '#1B1B18',
        bgPanel: '#1B1B18',
        bgCard: '#21211D',
        bgElevated: '#1F1F1B',
        textMain: '#E8E8E3',
        textMuted: '#9A9A8F',
        textTertiary: '#7A7A71',
        textDim: '#5E5E57',
        accent: '#6EE7B7',
        accentFg: '#06120C',
        accent2: '#B5B0A8',
        border: '#2A2A26',
        borderStrong: '#3A3A35',
        error: '#f87171',
        warning: '#fbbf24',
        success: '#5ec490',
        info: '#60a5fa',
    },
    light: {
        bgDeep: '#FAFAF7',
        bgBase: '#FFFFFF',
        bgSurface: '#F2F2ED',
        bgPanel: '#F2F2ED',
        bgCard: '#EBEBE4',
        bgElevated: '#FFFFFF',
        textMain: '#1A1A16',
        textMuted: '#6B6B60',
        textTertiary: '#86867A',
        textDim: '#A0A096',
        accent: '#047857',
        accentFg: '#FFFFFF',
        accent2: '#5F635C',
        border: '#DEDED6',
        borderStrong: '#C2C2B8',
        error: '#dc2626',
        warning: '#b45309',
        success: '#15803d',
        info: '#2563eb',
    },
};

export type CustomThemeMode = 'dark' | 'light';
export type CustomThemeAppearance = 'base' | 'contrast';

/**
 * Every authored token always has a value, for both modes. A theme that is
 * missing one cannot exist: `completeCustomTheme` fills the gap from these
 * defaults before the map ever reaches `applyCustomTheme`, so a half-authored
 * file renders as a whole theme rather than as a stylesheet with holes in it.
 */
export function completeCustomTheme(tokens: CustomTheme | null | undefined, mode: CustomThemeMode): CustomTheme {
    const out: CustomTheme = { ...CUSTOM_THEME_DEFAULTS[mode] };
    if (!tokens) return out;
    for (const meta of CUSTOM_THEME_TOKENS) {
        const value = tokens[meta.key];
        if (typeof value === 'string' && value.trim()) out[meta.key] = value.trim();
    }
    return out;
}

const THEME_CLASS_RE = /^theme-/;

/**
 * `<html>` carries the active theme class plus utility classes that must
 * survive a theme change (`no-theme-transition`, set once at boot). Rewriting
 * className wholesale drops the latter and animates every :root transition.
 */
export function replaceThemeClass(root: HTMLElement, next: string | null) {
    const kept = Array.from(root.classList).filter((c) => !THEME_CLASS_RE.test(c));
    root.className = [...kept, ...(next ? [next] : [])].join(' ');
}

/**
 * The high-contrast setting of the custom theme currently on screen, kept
 * per-mode so a mode flip re-applies the same appearance. It lives here rather
 * than in the document because `uiStore.applyEffectiveTheme()` (a file this
 * feature does not own) calls `applyCustomTheme` with two arguments, and the
 * alternative was a custom theme silently losing its contrast on the next
 * system-theme change.
 */
const activeAppearance: Record<CustomThemeMode, CustomThemeAppearance> = {
    dark: 'base',
    light: 'base',
};

export function setCustomThemeAppearance(mode: CustomThemeMode, appearance: CustomThemeAppearance): void {
    activeAppearance[mode] = appearance;
}

export function customThemeAppearance(mode: CustomThemeMode): CustomThemeAppearance {
    return activeAppearance[mode];
}

function defaultRoot(): HTMLElement | null {
    return typeof document === 'undefined' ? null : document.documentElement;
}

/**
 * Every inline property a custom theme can own: the authored token ladder plus
 * the high-contrast overlay. Clearing the set (rather than only the tokens in
 * one document) is what makes a switch back to a built-in theme complete.
 */
export const CUSTOM_THEME_PROPERTY_KEYS: readonly string[] = [
    ...CUSTOM_THEME_TOKENS.map((t) => t.cssVar),
    ...Object.keys(CUSTOM_CONTRAST_PROPS),
];

/**
 * The exact inline properties a custom theme writes, as data. The theme
 * service uses this to describe an application before touching a document;
 * `applyCustomTheme` uses it to perform one.
 */
export function customThemeProperties(
    tokens: CustomTheme,
    mode: CustomThemeMode,
    appearance: CustomThemeAppearance = activeAppearance[mode],
): Record<string, string> {
    const complete = completeCustomTheme(tokens, mode);
    const props: Record<string, string> = {};
    for (const meta of CUSTOM_THEME_TOKENS) props[meta.cssVar] = complete[meta.key];
    if (appearance === 'contrast') Object.assign(props, CUSTOM_CONTRAST_PROPS);
    return props;
}

export function applyCustomTheme(
    tokens: CustomTheme,
    mode: CustomThemeMode,
    appearance: CustomThemeAppearance = activeAppearance[mode],
    root: HTMLElement | null = defaultRoot(),
) {
    if (!root) return;
    // Contrast properties are conditional: switching an active custom theme
    // back to "base" must remove the overlay, not just stop writing it.
    for (const cssVar of Object.keys(CUSTOM_CONTRAST_PROPS)) {
        if (appearance !== 'contrast') root.style.removeProperty(cssVar);
    }
    for (const [cssVar, value] of Object.entries(customThemeProperties(tokens, mode, appearance))) {
        root.style.setProperty(cssVar, value);
    }
    activeAppearance[mode] = appearance;
    replaceThemeClass(root, mode === 'dark' ? 'theme-custom-dark' : 'theme-custom-light');
}

export function clearCustomTheme(root: HTMLElement | null = defaultRoot()) {
    if (!root) return;
    for (const cssVar of CUSTOM_THEME_PROPERTY_KEYS) {
        root.style.removeProperty(cssVar);
    }
    activeAppearance.dark = 'base';
    activeAppearance.light = 'base';
    replaceThemeClass(root, null);
}

export function coerceCustomTheme(value: unknown): CustomTheme | null {
    if (value && typeof value === 'object' && !Array.isArray(value)) {
        const tokens: CustomTheme = {};
        for (const meta of CUSTOM_THEME_TOKENS) {
            const v = (value as Record<string, unknown>)[meta.key];
            if (typeof v === 'string' && v) tokens[meta.key] = v;
        }
        return Object.keys(tokens).length > 0 ? tokens : null;
    }
    if (typeof value === 'string' && value.trim()) {
        try {
            const parsed = JSON.parse(value);
            if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
                return coerceCustomTheme(parsed);
            }
        } catch {
            return null;
        }
    }
    return null;
}

/**
 * Read a built-in theme's own values off a throwaway element carrying its
 * class, so a forked custom theme starts as an exact copy rather than as a
 * hand-guessed approximation of it. Reading from a detached node would resolve
 * only `:root`, which is the dark TYDL palette for every built-in theme.
 *
 * Cached because the 20 built-in palettes are static for the life of the
 * document, and this runs inside React render (a theme list swatch resolves its
 * document on every render) - appending a probe node per render would be a
 * side effect in the render path.
 */
const builtinTokenCache = new Map<string, CustomTheme>();

export function readBuiltinThemeTokens(id: string, mode: CustomThemeMode): CustomTheme {
    const cacheKey = `${mode}:${id}`;
    const cached = builtinTokenCache.get(cacheKey);
    if (cached) return { ...cached };
    if (typeof document === 'undefined') return { ...CUSTOM_THEME_DEFAULTS[mode] };
    const probe = document.createElement('div');
    probe.className = `theme-${id}`;
    probe.style.position = 'absolute';
    probe.style.width = '0';
    probe.style.height = '0';
    probe.style.visibility = 'hidden';
    probe.style.pointerEvents = 'none';
    document.documentElement.appendChild(probe);
    const computed = getComputedStyle(probe);
    const tokens: CustomTheme = {};
    for (const meta of CUSTOM_THEME_TOKENS) {
        const value = computed.getPropertyValue(meta.cssVar).trim();
        if (value) tokens[meta.key] = value;
    }
    probe.remove();
    const complete = completeCustomTheme(tokens, mode);
    builtinTokenCache.set(cacheKey, complete);
    return { ...complete };
}

export interface ThemeStateLike {
    themeMode?: 'light' | 'dark' | 'system' | string;
    darkThemeId?: string;
    lightThemeId?: string;
    customDarkTheme?: CustomTheme | string | null;
    customLightTheme?: CustomTheme | string | null;
    theme?: string;
}

export interface ResolvedTheme {
    id: string;
    mode: CustomThemeMode;
    custom: CustomTheme | null;
}

export function resolveEffectiveTheme(state: ThemeStateLike | null | undefined, systemDark: boolean): ResolvedTheme {
    const mode: CustomThemeMode =
        state?.themeMode === 'system'
            ? systemDark ? 'dark' : 'light'
            : state?.themeMode === 'light'
                ? 'light'
                : 'dark';
    const fallbackId = mode === 'dark' ? 'crew' : 'light';
    const requestedId = (mode === 'dark' ? state?.darkThemeId : state?.lightThemeId) || state?.theme || fallbackId;
    const custom =
        requestedId === 'custom-dark' || requestedId === 'custom-light'
            ? coerceCustomTheme(mode === 'dark' ? state?.customDarkTheme : state?.customLightTheme)
            : null;
    const id = custom
        ? requestedId
        : requestedId === 'custom-dark' || requestedId === 'custom-light'
            ? fallbackId
            : requestedId;
    return { id, mode, custom };
}
