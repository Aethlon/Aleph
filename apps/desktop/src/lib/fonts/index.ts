import { invoke } from '@tauri-apps/api/core';
import { create } from 'zustand';
import { registerInstalledEditorFonts } from '../editor/editorSettings';

export interface InstalledFont {
    /** Base name inside the font directory - the identity used for removal. */
    fileName: string;
    family: string;
    label: string;
    format: string;
    mime: string;
    weight: number;
    italic: boolean;
    sizeBytes: number;
}

export interface FontIssue {
    source: string;
    message: string;
}

interface FontFaceSource {
    fileName: string;
    family: string;
    mime: string;
    weight: number;
    italic: boolean;
    base64: string;
}

export const FONT_FILE_FILTERS = [{ name: 'Font', extensions: ['ttf', 'otf', 'woff2', 'woff'] }];

/** Families HARU ships, mirrored from the @font-face rules in `index.css`. */
export const BUILTIN_FONT_FAMILIES = [
  { id: 'Inter', label: 'Inter (Sans UI)', fallback: 'sans-serif' },
  { id: 'DM Sans', label: 'DM Sans (Sans UI)', fallback: 'sans-serif' },
  { id: 'JetBrains Mono', label: 'JetBrains Mono (Mono)', fallback: 'monospace' },
] as const;

export interface FontChoice {
  id: string;
  label: string;
  stack: string;
}

/**
 * The app's font-family list, installed fonts first.
 *
 * The value is the plain family name, not an id: `uiStore.appFontStack` writes
 * it straight into `--font-sans`, so anything that is not a family name resolves
 * to the browser default and the setting silently does nothing. Two files of
 * the same family (a regular and a bold face, say) collapse to one entry - they
 * are one family to the CSS cascade, and offering the same value twice would be
 * a control that cannot show which one is selected.
 */
export function appFontChoices(fonts: readonly InstalledFont[]): FontChoice[] {
  const seen = new Set<string>();
  const installed: FontChoice[] = [];
  for (const font of fonts) {
    const key = font.family.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    installed.push({
      id: font.family,
      label: font.label,
      stack: fontStack(font.family, isMonospaceFamily(font.family) ? 'monospace' : 'sans-serif'),
    });
  }
  const builtin: FontChoice[] = BUILTIN_FONT_FAMILIES
    // An installed copy of a shipped family is the same CSS family; offering it
    // twice would be two rows the picker could not tell apart.
    .filter((f) => !seen.has(f.id.toLowerCase()))
    .map((f) => ({
      id: f.id,
      label: f.label,
      stack: fontStack(f.id, f.fallback),
    }));
  return [...installed, ...builtin];
}

export interface FontState {
    fonts: InstalledFont[];
    status: 'idle' | 'loading' | 'ready' | 'error';
    /** A file that is installed but whose `@font-face` would not load. */
    problems: FontIssue[];
    refresh: () => Promise<void>;
    install: (paths: string[]) => Promise<{ installed: InstalledFont[]; errors: FontIssue[] }>;
    remove: (fileName: string) => Promise<void>;
}

const faces = new Map<string, FontFace>();

/** A monospace family name, so an installed code font lands in the right slot. */
export function isMonospaceFamily(family: string): boolean {
    return /mono|code|courier|consolas|menlo/i.test(family);
}

export function fontStack(family: string, fallback: string): string {
    return `'${family.replace(/'/g, '')}', ${fallback}`;
}

export const useFontStore = create<FontState>()((set, get) => ({
    fonts: [],
    status: 'idle',
    problems: [],

    refresh: async () => {
        set({ status: 'loading' });
        let listed: InstalledFont[] = [];
        try {
            const res = await invoke<InstalledFont[]>('font_list');
            // `refresh` is entered from a `void ensureFontsLoaded()` at import
            // time, so anything thrown here becomes an unhandled rejection with
            // no owner. Coerce instead of iterating blind.
            if (!Array.isArray(res)) {
                throw new Error('font_list did not return a list');
            }
            listed = res;
        } catch (e) {
            set({
                status: 'error',
                problems: [{ source: 'font directory', message: e instanceof Error ? e.message : String(e) }],
            });
            return;
        }
        // A font that was removed outside the app leaves its face behind; drop
        // those before registering the current directory contents.
        for (const fileName of Array.from(faces.keys())) {
            if (!listed.some((f) => f.fileName === fileName)) {
                document.fonts.delete(faces.get(fileName) as FontFace);
                faces.delete(fileName);
            }
        }
        const problems: FontIssue[] = [];
        for (const font of listed) {
            const problem = await registerFace(font);
            if (problem) problems.push(problem);
        }
        set({ status: 'ready', fonts: listed, problems });
        registerInstalledEditorFonts(listed);
    },

    install: async (paths) => {
        const result = await invoke<{ installed: InstalledFont[]; errors: FontIssue[] }>('font_install', { paths });
        const problems = [...get().problems];
        for (const font of result.installed) {
            const problem = await registerFace(font);
            if (problem) problems.push(problem);
        }
        const next = [...get().fonts];
        for (const font of result.installed) {
            if (!next.some((f) => f.fileName === font.fileName)) next.push(font);
        }
        set({ fonts: next, problems });
        registerInstalledEditorFonts(next);
        return result;
    },

    remove: async (fileName) => {
        await invoke('font_remove', { fileName });
        const face = faces.get(fileName);
        if (face) {
            // Removing the face is what actually stops the family from being
            // offered: the file is gone but a stale `@font-face` would keep
            // resolving to the in-memory copy for the rest of this session.
            try {
                document.fonts.delete(face);
            } catch {
                /* older engines: the family simply stops resolving */
            }
            faces.delete(fileName);
        }
        const fonts = get().fonts.filter((f) => f.fileName !== fileName);
        set({ fonts, problems: get().problems.filter((p) => p.source !== fileName) });
        registerInstalledEditorFonts(fonts);
    },
}));

async function buildFace(font: InstalledFont): Promise<FontFace> {
    const source = await invoke<FontFaceSource>('font_face', { fileName: font.fileName });
    const url = `data:${source.mime};base64,${source.base64}`;
    const face = new FontFace(source.family, `url("${url}")`, {
        weight: String(source.weight),
        style: source.italic ? 'italic' : 'normal',
    });
    await face.load();
    document.fonts.add(face);
    return face;
}

/**
 * Register one installed font as an `@font-face`. Returns the reason it could
 * not be registered rather than swallowing it: a font file that parses but does
 * not load has to be visible in the UI, because the alternative is a family
 * that silently falls back to the system font.
 */
async function registerFace(font: InstalledFont): Promise<FontIssue | null> {
    if (faces.has(font.fileName)) return null;
    if (typeof FontFace === 'undefined' || typeof document === 'undefined') {
        return { source: font.fileName, message: 'This build cannot register fonts at runtime' };
    }
    try {
        faces.set(font.fileName, await buildFace(font));
        return null;
    } catch (e) {
        return { source: font.fileName, message: e instanceof Error ? e.message : String(e) };
    }
}

let pending: Promise<void> | null = null;

/**
 * Discover and register the installed fonts. Idempotent and concurrent-safe: the
 * theme picker and the Appearance tab both ask for this on mount, and a second
 * scan must not re-read every font file.
 */
export function ensureFontsLoaded(): Promise<void> {
    if (pending) return pending;
    // Callers fire-and-forget this (`void ensureFontsLoaded()`), so the promise
    // handed back must be incapable of rejecting — an unhandled rejection would
    // surface in the host and fail an otherwise clean run. `refresh` records its
    // own failure in the store, so swallowing here loses nothing.
    pending = useFontStore.getState()
        .refresh()
        .catch(() => undefined);
    return pending;
}

/** Pick font files off disk. The copy into app data happens in Rust. */
export async function pickFontFiles(): Promise<string[]> {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const picked = await open({ title: 'Add fonts', multiple: true, filters: FONT_FILE_FILTERS });
    if (!picked) return [];
    return Array.isArray(picked) ? picked.filter((p): p is string => typeof p === 'string') : [picked];
}

export async function installPickedFonts(): Promise<{ installed: InstalledFont[]; errors: FontIssue[] } | null> {
    const paths = await pickFontFiles();
    if (paths.length === 0) return null;
    return useFontStore.getState().install(paths);
}

export function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} kB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
