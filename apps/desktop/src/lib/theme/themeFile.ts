import { invoke } from '../transport';
import {
    customThemeFileName,
    parseCustomThemeFile,
    serializeCustomThemeFile,
    type CustomThemeDocument,
    type ThemeValidationError,
} from './schema';

export type ThemeFileOutcome =
    | { status: 'saved'; path: string }
    | { status: 'cancelled' }
    | { status: 'invalid'; errors: ThemeValidationError[] }
    | { status: 'failed'; message: string };

export type ThemeImportOutcome =
    | { status: 'imported'; document: CustomThemeDocument; path: string }
    | { status: 'cancelled' }
    | { status: 'invalid'; errors: ThemeValidationError[]; path: string }
    | { status: 'failed'; message: string; path?: string };

/**
 * Export a theme to a `.json` the user chose in a native save dialog. The
 * dialog plugin only hands back a path - there is no fs plugin in this build,
 * so `write_user_json_file` does the write.
 */
export async function exportCustomThemeFile(document: CustomThemeDocument): Promise<ThemeFileOutcome> {
    const { save } = await import('@tauri-apps/plugin-dialog');
    const path = await save({
        title: 'Export theme',
        defaultPath: customThemeFileName(document.name),
        filters: [{ name: 'Aleph theme', extensions: ['json'] }],
    });
    if (!path) return { status: 'cancelled' };
    try {
        await invoke('write_user_json_file', { path, content: serializeCustomThemeFile(document) });
        return { status: 'saved', path };
    } catch (e) {
        return { status: 'failed', message: e instanceof Error ? e.message : String(e) };
    }
}

/**
 * Import a theme from a `.json` the user chose. Validation happens in the
 * parser, not here, so the caller gets field paths to show rather than a
 * boolean.
 */
export async function importCustomThemeFile(): Promise<ThemeImportOutcome> {
    const { open } = await import('@tauri-apps/plugin-dialog');
    const picked = await open({
        title: 'Import theme',
        multiple: false,
        filters: [{ name: 'Aleph theme', extensions: ['json'] }],
    });
    const path = Array.isArray(picked) ? picked[0] : picked;
    if (typeof path !== 'string' || !path) return { status: 'cancelled' };

    let text: string;
    try {
        text = await invoke('read_user_json_file', { path });
    } catch (e) {
        return { status: 'failed', path, message: e instanceof Error ? e.message : String(e) };
    }

    const parsed = parseCustomThemeFile(text);
    if (!parsed.ok) return { status: 'invalid', errors: parsed.errors, path };
    return { status: 'imported', document: parsed.document, path };
}
