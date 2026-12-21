import {
    THEMES,
    CUSTOM_THEME_TOKENS,
    CUSTOM_THEME_TOKEN_KEYS,
    completeCustomTheme,
    readBuiltinThemeTokens,
    type CustomTheme,
    type CustomThemeAppearance,
    type CustomThemeMode,
} from './themes';

/**
 * A custom theme is a document, not a bag of pickers - the same shape VS Code
 * writes to disk, so a theme can be authored by hand, copied between machines
 * and diffed in review.
 *
 *   {
 *     "version": 1,
 *     "name": "Nord, but deeper",
 *     "mode": "dark",
 *     "appearance": "base",
 *     "base": "nord",
 *     "tokens": { "bgDeep": "#0f1116", "accent": "#88c0d0" }
 *   }
 *
 * `tokens` holds only what the author overrode. `base` names the built-in theme
 * the rest is inherited from, and `resolveCustomTheme` fills every gap from the
 * per-mode defaults, so an imported file with two colours in it is still a
 * complete theme. Export always writes the resolved set, which is what makes a
 * file portable: the recipient's built-in palette cannot change underneath it.
 */
export const CUSTOM_THEME_SCHEMA_VERSION = 1;
export const CUSTOM_THEME_FILE_SUFFIX = '.haru-theme.json';

export interface CustomThemeDocument {
    /** Stable library key. Assigned on creation; a rename must not change it. */
    id: string;
    version: number;
    name: string;
    mode: CustomThemeMode;
    appearance: CustomThemeAppearance;
    /** Built-in theme this was forked from, or null for a from-scratch theme. */
    base: string | null;
    tokens: CustomTheme;
}

export function newCustomThemeId(): string {
    const rand =
        typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
            ? crypto.randomUUID()
            : `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
    return `theme-${rand}`;
}

export interface ThemeValidationError {
    /** Dotted path into the document, e.g. `tokens.accent`. Empty for the root. */
    path: string;
    message: string;
}

export type CustomThemeParseResult =
    | { ok: true; document: CustomThemeDocument; errors: [] }
    | { ok: false; document: null; errors: ThemeValidationError[] };

const MAX_NAME_LENGTH = 64;

const HEX_RE = /^#(?:[0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const FUNCTIONAL_RE = /^(?:rgba?|hsla?)\(\s*[-0-9a-z%.,/ ]+\)$/i;

/**
 * A theme value ends up in a CSS custom property, so almost anything would
 * parse. The allowlist exists to stop a shared theme file from smuggling in
 * `url(...)` or an unbalanced expression that would silently blank the token
 * instead of failing loudly at import time.
 */
export function isThemeColorValue(value: unknown): value is string {
    if (typeof value !== 'string') return false;
    const v = value.trim();
    if (v.length === 0 || v.length > 64) return false;
    return HEX_RE.test(v) || FUNCTIONAL_RE.test(v);
}

export function isCustomThemeMode(value: unknown): value is CustomThemeMode {
    return value === 'dark' || value === 'light';
}

export function isCustomThemeAppearance(value: unknown): value is CustomThemeAppearance {
    return value === 'base' || value === 'contrast';
}

export function isBuiltinThemeId(value: unknown): value is string {
    return typeof value === 'string' && THEMES.some((t) => t.id === value);
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function unknownTokenKeys(tokens: Record<string, unknown>): string[] {
    return Object.keys(tokens).filter((k) => !CUSTOM_THEME_TOKEN_KEYS.includes(k));
}

/**
 * Validate an already-decoded value. Returns errors rather than throwing so a
 * bad file is a reportable outcome in the UI, not an exception the user cannot
 * act on.
 */
export function parseCustomThemeDocument(value: unknown): CustomThemeParseResult {
    const errors: ThemeValidationError[] = [];

    if (!isPlainObject(value)) {
        return { ok: false, document: null, errors: [{ path: '', message: 'A theme file must contain a JSON object' }] };
    }

    if (value.version !== undefined) {
        if (typeof value.version !== 'number' || !Number.isInteger(value.version)) {
            errors.push({ path: 'version', message: 'version must be a whole number' });
        } else if (value.version !== CUSTOM_THEME_SCHEMA_VERSION) {
            errors.push({
                path: 'version',
                message: `version ${value.version} is not supported (this build reads version ${CUSTOM_THEME_SCHEMA_VERSION})`,
            });
        }
    }

    const name = typeof value.name === 'string' ? value.name.trim() : '';
    if (!name) {
        errors.push({ path: 'name', message: 'name is required' });
    } else if (name.length > MAX_NAME_LENGTH) {
        errors.push({ path: 'name', message: `name must be ${MAX_NAME_LENGTH} characters or fewer` });
    }

    let mode: CustomThemeMode | null = null;
    if (!isCustomThemeMode(value.mode)) {
        errors.push({ path: 'mode', message: 'mode must be "dark" or "light"' });
    } else {
        mode = value.mode;
    }

    let appearance: CustomThemeAppearance = 'base';
    if (value.appearance !== undefined && !isCustomThemeAppearance(value.appearance)) {
        errors.push({ path: 'appearance', message: 'appearance must be "base" or "contrast"' });
    } else if (isCustomThemeAppearance(value.appearance)) {
        appearance = value.appearance;
    }

    let base: string | null = null;
    if (value.base !== undefined && value.base !== null) {
        if (typeof value.base !== 'string') {
            errors.push({ path: 'base', message: 'base must be the id of a built-in theme' });
        } else if (!isBuiltinThemeId(value.base)) {
            errors.push({ path: 'base', message: `"${value.base}" is not a built-in theme` });
        } else {
            const builtin = THEMES.find((t) => t.id === value.base);
            if (mode && builtin && builtin.mode !== mode) {
                errors.push({
                    path: 'base',
                    message: `${value.base} is a ${builtin.mode} theme but this document is ${mode}`,
                });
            } else {
                base = value.base;
            }
        }
    }

    const tokens: CustomTheme = {};
    if (value.tokens === undefined) {
        errors.push({ path: 'tokens', message: 'tokens is required' });
    } else if (!isPlainObject(value.tokens)) {
        errors.push({ path: 'tokens', message: 'tokens must be an object of colour values' });
    } else {
        for (const key of unknownTokenKeys(value.tokens)) {
            errors.push({ path: `tokens.${key}`, message: `"${key}" is not a theme token` });
        }
        for (const meta of CUSTOM_THEME_TOKENS) {
            const raw = value.tokens[meta.key];
            if (raw === undefined) continue;
            if (!isThemeColorValue(raw)) {
                errors.push({
                    path: `tokens.${meta.key}`,
                    message: `${meta.label} must be a hex or rgb() colour`,
                });
                continue;
            }
            tokens[meta.key] = String(raw).trim();
        }
    }

    if (errors.length > 0 || mode === null) {
        return { ok: false, document: null, errors };
    }

    return {
        ok: true,
        document: {
            // A file cannot dictate a library key, so an imported document always
            // gets a fresh one; the file's own identity is its name.
            id: newCustomThemeId(),
            version: CUSTOM_THEME_SCHEMA_VERSION,
            name: name || 'Custom theme',
            mode,
            appearance,
            base,
            tokens,
        },
        errors: [],
    };
}

/** Parse theme file text. A JSON syntax error is reported like any other. */
export function parseCustomThemeFile(text: string): CustomThemeParseResult {
    const trimmed = (text ?? '').trim();
    if (!trimmed) {
        return { ok: false, document: null, errors: [{ path: '', message: 'That file is empty' }] };
    }
    let decoded: unknown;
    try {
        decoded = JSON.parse(trimmed);
    } catch (e) {
        const message = e instanceof Error ? e.message : String(e);
        return { ok: false, document: null, errors: [{ path: '', message: `Not valid JSON - ${message}` }] };
    }
    return parseCustomThemeDocument(decoded);
}

/**
 * The complete token map for a document. Never partial: the authored tokens
 * win, the built-in base fills what they do not, and the per-mode defaults fill
 * the rest. This is the single place full coverage is established.
 */
export function resolveCustomTheme(document: CustomThemeDocument): CustomTheme {
    const base = document.base
        ? readBuiltinThemeTokens(document.base, document.mode)
        : { ...completeCustomTheme(null, document.mode) };
    return completeCustomTheme({ ...base, ...document.tokens }, document.mode);
}

export function customThemeFromBuiltin(builtinId: string, name?: string): CustomThemeDocument {
    const builtin = THEMES.find((t) => t.id === builtinId);
    const mode: CustomThemeMode = builtin ? builtin.mode : 'dark';
    const tokens = readBuiltinThemeTokens(builtinId, mode);
    return {
        id: newCustomThemeId(),
        version: CUSTOM_THEME_SCHEMA_VERSION,
        name: name ?? (builtin ? `${builtin.label} (custom)` : 'Custom theme'),
        mode,
        appearance: 'base',
        base: isBuiltinThemeId(builtinId) ? builtinId : null,
        tokens,
    };
}

export function blankCustomTheme(mode: CustomThemeMode, name?: string): CustomThemeDocument {
    return {
        id: newCustomThemeId(),
        version: CUSTOM_THEME_SCHEMA_VERSION,
        name: name ?? (mode === 'dark' ? 'My dark theme' : 'My light theme'),
        mode,
        appearance: 'base',
        base: null,
        tokens: completeCustomTheme(null, mode),
    };
}

export function cloneCustomThemeDocument(document: CustomThemeDocument): CustomThemeDocument {
    return { ...document, tokens: { ...document.tokens } };
}

/**
 * The on-disk form. The resolved token set is written out in full so the file
 * carries its own colours rather than a reference to a built-in palette that
 * could change; `base` stays as provenance for the reader.
 */
export function serializeCustomThemeFile(document: CustomThemeDocument): string {
    const resolved = resolveCustomTheme(document);
    const tokens: CustomTheme = {};
    for (const meta of CUSTOM_THEME_TOKENS) {
        tokens[meta.key] = resolved[meta.key];
    }
    return `${JSON.stringify(
        {
            version: CUSTOM_THEME_SCHEMA_VERSION,
            name: document.name,
            mode: document.mode,
            appearance: document.appearance,
            base: document.base,
            tokens,
        },
        null,
        2,
    )}\n`;
}

export function customThemeFileName(name: string): string {
    const slug = name
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, '-')
        .replace(/^-+|-+$/g, '')
        .slice(0, 48);
    return `${slug || 'theme'}${CUSTOM_THEME_FILE_SUFFIX}`;
}
