// agentDecorations.ts - singleton that tracks registered Monaco editor
// instances by file path and applies/clears agent-write decorations + read-only
// locks when the Rust harness is actively writing a file.
//
// Subscribed events (via globalEventBus):
//   agent-stream:tool_call_start  ? applyAgentLock for write-category tools
//   agent-stream:tool_call_end    ? clearAgentLock for write-category tools
//   agent-stream:finish           ? clearAllAgentLocks
//   agent-stream:error            ? clearAllAgentLocks
//
// Emitted events:
//   haru:agent-lock-changed  { path, locked: true,  runId } — lock applied
//   haru:agent-lock-changed  { path, locked: false }        — lock cleared

import * as monaco from 'monaco-editor';
import { globalEventBus } from '../agent/stream/event-bus';

// -- Constants ----------------------------------------------------------------

const WRITE_TOOLS = new Set([
  'write_file',
  'edit_file',
  'apply_patch',
  'str_replace_based_edit_tool',
  'create_file',
  'fs_write',
]);

// -- Types --------------------------------------------------------------------

type Editor = monaco.editor.IStandaloneCodeEditor;

interface LockEntry {
  runId: string;
  decorationIdsByEditor: Map<Editor, string[]>;
}

// -- Module state -------------------------------------------------------------

// Maps file path ? set of all editor instances currently showing that path.
// A path can have two entries when split-pane mode is active.
const editorsByPath = new Map<string, Set<Editor>>();

// Maps file path ? active agent lock (decorations + runId).
const activeLocks = new Map<string, LockEntry>();

let initialized = false;

/** Reset initialization flag and clear all state - for testing only. */
export function _resetAgentDecorationsForTesting(): void {
  initialized = false;
  editorsByPath.clear();
  activeLocks.clear();
}

// -- Private helper -----------------------------------------------------------

/**
 * Applies the agent-write decoration and read-only lock to a single editor
 * instance and records the Monaco decoration IDs in the lock entry so they
 * can be removed later.
 */
function _applyToEditor(editor: Editor, runId: string, lock: LockEntry): void {
  void runId; // available for future telemetry; unused in body
  const model = editor.getModel();
  if (!model) return;

  const ids = editor.deltaDecorations([], [
    {
      range: model.getFullModelRange(),
      options: {
        isWholeLine: true,
        className: 'haru-agent-edit-line',
        glyphMarginClassName: 'haru-agent-edit-glyph',
        overviewRuler: {
          color: 'var(--accent)',
          position: monaco.editor.OverviewRulerLane.Right,
        },
      },
    },
  ]);

  editor.updateOptions({ readOnly: true });
  lock.decorationIdsByEditor.set(editor, ids);
}

// -- Editor registry ----------------------------------------------------------

/**
 * Register a Monaco editor instance for a given file path.
 * Called by `MonacoEditor.tsx` from `handleMount`.
 * If an agent lock is already active for this path (e.g. the user opened the
 * file while the agent was writing it), the decoration is applied immediately.
 */
export function registerEditor(path: string, editor: Editor): void {
  if (!editorsByPath.has(path)) {
    editorsByPath.set(path, new Set());
  }
  editorsByPath.get(path)!.add(editor);

  // Re-apply existing lock to this newly registered editor
  const lock = activeLocks.get(path);
  if (lock) {
    _applyToEditor(editor, lock.runId, lock);
  }
}

/**
 * Unregister a Monaco editor instance for a given file path.
 * Called by `MonacoEditor.tsx` from the cleanup `useEffect`.
 */
export function unregisterEditor(path: string, editor: Editor): void {
  const set = editorsByPath.get(path);
  if (set) {
    set.delete(editor);
    if (set.size === 0) {
      editorsByPath.delete(path);
    }
  }
  // Remove this editor's decoration tracking from any active lock
  activeLocks.get(path)?.decorationIdsByEditor.delete(editor);
}

// -- Lock management ----------------------------------------------------------

/**
 * Apply an agent-write lock to all registered editors for `path`.
 * Emits `haru:agent-lock-changed` with `locked: true` so `MonacoEditor`
 * can render the "agent writing" toolbar chip.
 */
export function applyAgentLock(path: string, runId: string): void {
  const lock: LockEntry = { runId, decorationIdsByEditor: new Map() };
  activeLocks.set(path, lock);

  for (const editor of editorsByPath.get(path) ?? []) {
    _applyToEditor(editor, runId, lock);
  }

  globalEventBus.emit('haru:agent-lock-changed', { path, locked: true, runId });
}

/**
 * Clear the agent-write lock for `path`, restoring editable state and removing
 * all decorations from every registered editor for that path.
 * Emits `haru:agent-lock-changed` with `locked: false`.
 */
export function clearAgentLock(path: string): void {
  const lock = activeLocks.get(path);
  if (!lock) return;

  for (const editor of editorsByPath.get(path) ?? []) {
    const ids = lock.decorationIdsByEditor.get(editor) ?? [];
    editor.deltaDecorations(ids, []);
    editor.updateOptions({ readOnly: false });
  }

  activeLocks.delete(path);
  globalEventBus.emit('haru:agent-lock-changed', { path, locked: false });
}

/**
 * Clear all active agent locks across all paths.
 * Called on `agent-stream:finish` and `agent-stream:error` to ensure no
 * decorations get stuck when a run ends without a matching `tool_call_end`.
 */
export function clearAllAgentLocks(): void {
  for (const path of [...activeLocks.keys()]) {
    clearAgentLock(path);
  }
}

// -- Initialisation -----------------------------------------------------------

/**
 * Subscribe to globalEventBus events. Idempotent - safe to call multiple times.
 * Called once at module level from `MonacoEditor.tsx` via `initAgentDecorations()`.
 */
export function initAgentDecorations(): void {
  if (initialized) return;
  initialized = true;

  globalEventBus.on('agent-stream:tool_call_start', (payload: unknown) => {
    const p = payload as { tool_name?: string; path?: string; run_id?: string };
    if (p?.tool_name && WRITE_TOOLS.has(p.tool_name) && p?.path) {
      applyAgentLock(p.path, p.run_id ?? 'unknown');
    }
  });

  globalEventBus.on('agent-stream:tool_call_end', (payload: unknown) => {
    const p = payload as { tool_name?: string; path?: string };
    if (p?.tool_name && WRITE_TOOLS.has(p.tool_name) && p?.path) {
      clearAgentLock(p.path);
    }
  });

  globalEventBus.on('agent-stream:finish', () => clearAllAgentLocks());
  globalEventBus.on('agent-stream:error', () => clearAllAgentLocks());
}
