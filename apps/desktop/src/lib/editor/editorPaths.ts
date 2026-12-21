/**
 * Pure file-path helpers shared by the editor and the agent window.
 *
 * This module deliberately imports nothing — in particular not `monaco-editor`
 * — so agent-window surfaces (editor status, hierarchy, trace status) can use
 * path/extension math without dragging the Monaco editor bundle into the ADE
 * chunk graph. `monacoSetup.ts` re-exports both helpers for its IDE callers;
 * the definitions live here, next to no state, so both windows share one
 * implementation.
 */

/** `C:\x\y.ts` / `/x/y.ts` / `x/y.ts` -> `file:///...` URI (as monaco models use). */
export function pathToUri(path: string): string {
  if (path.startsWith('file://')) return path;
  const normalized = path.replace(/\\/g, '/');
  if (normalized.startsWith('/')) return `file://${normalized}`;
  return `file:///${normalized}`;
}

/** Lower-cased extension of a file name, without the dot; `''` when there is none. */
export function extForName(name: string): string {
  const m = /\.([A-Za-z0-9]+)$/.exec(name);
  return m ? m[1].toLowerCase() : '';
}
