// Editor action helpers shared by the editor context menu and the command
// palette. Every id below is a verified monaco 0.56 core action (grepped from
// esm/vs/editor/contrib/**), so a missing id is a real signal rather than a
// silently dead menu entry.
import type * as Monaco from 'monaco-editor';
import type { LspTextEdit } from '../../lib/lsp/workspaceEdit';

export const EDITOR_ACTIONS = {
  cut: ['editor.action.clipboardCutAction'],
  copy: ['editor.action.clipboardCopyAction'],
  paste: ['editor.action.clipboardPasteAction'],
  goToDefinition: ['editor.action.revealDefinition'],
  goToReferences: ['editor.action.goToReferences'],
  rename: ['editor.action.rename'],
  formatDocument: ['editor.action.formatDocument'],
  formatSelection: ['editor.action.formatSelection'],
  quickFix: ['editor.action.quickFix'],
  toggleLineComment: ['editor.action.commentLine'],
  toggleBlockComment: ['editor.action.blockComment'],
  duplicateLine: ['editor.action.copyLinesDownAction'],
  moveLineUp: ['editor.action.moveLinesUpAction'],
  moveLineDown: ['editor.action.moveLinesDownAction'],
  deleteLine: ['editor.action.deleteLines'],
  find: ['actions.find'],
} as const;

export type EditorActionKey = keyof typeof EDITOR_ACTIONS;

/**
 * Run the first registered + supported action from `ids`.
 * Returns false when none is available, so callers can fall back instead of
 * showing a command that silently does nothing.
 */
export async function runEditorAction(
  editor: Monaco.editor.ICodeEditor,
  ids: readonly string[],
): Promise<boolean> {
  for (const id of ids) {
    const action = editor.getAction(id);
    if (!action) continue;
    try {
      if (!(await action.isSupported())) continue;
    } catch {
      continue;
    }
    await action.run();
    return true;
  }
  return false;
}

/** True when the action exists for this document right now. */
export async function hasEditorAction(
  editor: Monaco.editor.ICodeEditor,
  ids: readonly string[],
): Promise<boolean> {
  for (const id of ids) {
    const action = editor.getAction(id);
    if (!action) continue;
    try {
      if (await action.isSupported()) return true;
    } catch {
      /* an action that cannot report support is treated as unavailable */
    }
  }
  return false;
}

export async function notify(message: string, type: 'info' | 'error' | 'success' = 'info'): Promise<void> {
  const { useStore } = await import('../../store');
  useStore.getState().addNotification(message, type);
}

// -- Formatting ---------------------------------------------------------------

export interface FormatTarget {
  editor: Monaco.editor.ICodeEditor;
  path: string;
  ext: string;
  uri: string;
}

/**
 * Format through monaco's own action when a formatting provider is registered
 * for the language; otherwise call the Rust LSP proxy directly. Both paths end
 * in `model.pushEditOperations`, so the result is a single undoable edit.
 */
export async function formatDocument(target: FormatTarget): Promise<'formatted' | 'unchanged' | 'unavailable'> {
  if (await runEditorAction(target.editor, EDITOR_ACTIONS.formatDocument)) return 'formatted';

  const model = target.editor.getModel();
  if (!model || model.isDisposed() || !target.ext) return 'unavailable';
  try {
    const { getLspClient } = await import('../../lib/lsp/lspClient');
    const { pushLspTextEditsToModel } = await import('../../lib/lsp/workspaceEdit');
    const raw = await getLspClient().formatDocument(target.ext, target.uri);
    if (!Array.isArray(raw) || raw.length === 0) return 'unchanged';
    return pushLspTextEditsToModel(model, raw as LspTextEdit[]) ? 'formatted' : 'unchanged';
  } catch {
    return 'unavailable';
  }
}

// -- Add file to chat ---------------------------------------------------------

function parentDir(path: string): string | null {
  const idx = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
  return idx > 0 ? path.slice(0, idx) : null;
}

function relativeToRoot(path: string, root: string | null): string {
  if (!root) return path;
  const a = path.replace(/\\/g, '/');
  const r = root.replace(/\\/g, '/').replace(/\/+$/, '');
  if (a === r) return path.split(/[/\\]/).pop() || a;
  const prefix = `${r}/`;
  return a.startsWith(prefix) ? a.slice(prefix.length) : a;
}

/**
 * Put the file on the composer as an `@mention`, reveal the chat panel and
 * focus its input. The composer turns the mention token into a context pill, so
 * the pasted text is what actually reaches the agent.
 */
export async function addFileToChat(path: string): Promise<void> {
  const { useStore } = await import('../../store');
  const { useHaruStore } = await import('../../store/haruStore');
  const root = useHaruStore.getState().currentProject?.path ?? null;
  const mention = `@${relativeToRoot(path, root)} `;
  try {
    await navigator.clipboard.writeText(mention);
  } catch {
    await notify('Could not reach the clipboard.', 'error');
    return;
  }
  const st = useStore.getState();
  st.setRightPanelOpen(true);
  window.dispatchEvent(new CustomEvent('haru:focus-input'));
  await notify(`${mention.trim()} copied - paste it into the chat`, 'success');
}

// -- Run file in a terminal ---------------------------------------------------

/** Window key the terminal panel sets once its PTY is live. */
type PtyWindow = Window & { __haruActiveSession?: string | null };

const RUN_COMMANDS: Record<string, (name: string) => string> = {
  ts: (n) => `npx tsx ${n}`,
  tsx: (n) => `npx tsx ${n}`,
  js: (n) => `node ${n}`,
  mjs: (n) => `node ${n}`,
  cjs: (n) => `node ${n}`,
  jsx: (n) => `npx tsx ${n}`,
  py: (n) => `python ${n}`,
  rb: (n) => `ruby ${n}`,
  sh: (n) => `bash ${n}`,
  bash: (n) => `bash ${n}`,
  rs: (n) => `cargo run --bin ${n.replace(/\.rs$/, '')}`,
  go: (n) => `go run ${n}`,
  ps1: (n) => `pwsh -File ${n}`,
};

/** Shell command for a file, or null when the extension has no known runner. */
export function runCommandFor(path: string): string | null {
  const name = path.split(/[/\\]/).pop() ?? path;
  const ext = (/\.([A-Za-z0-9]+)$/.exec(name)?.[1] ?? '').toLowerCase();
  const build = RUN_COMMANDS[ext];
  if (!build) return null;
  return `"${name}"`.replace(/^"(.+)"$/, (_, inner: string) => build(inner));
}

/** How long to wait for the new terminal tab's PTY to come up. */
const PTY_WAIT_MS = 8000;

async function waitForLivePty(previous: string | null, timeoutMs = PTY_WAIT_MS): Promise<string | null> {
  const win = window as PtyWindow;
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const current = win.__haruActiveSession ?? null;
    if (current && current !== previous) return current;
    await new Promise<void>((resolve) => setTimeout(resolve, 60));
  }
  return null;
}

/**
 * Open a terminal in the file's folder and hand the run command to the live
 * PTY. TerminalPanel owns the write path (`haru:run-in-pty`); nothing here
 * touches xterm directly.
 */
export async function runFileInTerminal(
  path: string,
  options: { ptyTimeoutMs?: number } = {},
): Promise<void> {
  const { useStore } = await import('../../store');
  const st = useStore.getState();
  const win = window as PtyWindow;
  const previous = win.__haruActiveSession ?? null;
  const name = path.split(/[/\\]/).pop() ?? path;
  const command = runCommandFor(path);

  await st.createTerminalTab(parentDir(path) ?? st.currentDir, `Run: ${name}`);
  st.setTerminalVisible(true);

  if (!command) {
    await notify(`No known runner for ${name} — the file is in a terminal at its folder`, 'info');
    return;
  }

  const pty = await waitForLivePty(previous, options.ptyTimeoutMs ?? PTY_WAIT_MS);
  if (!pty) {
    await notify(`Terminal did not come up - run ${command} manually`, 'error');
    return;
  }
  window.dispatchEvent(new CustomEvent('haru:run-in-pty', { detail: { command } }));
  await notify(`Running ${command}`, 'success');
}
