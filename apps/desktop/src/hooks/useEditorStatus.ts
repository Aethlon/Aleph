// useEditorStatus - the ONE derivation of "what the focused editor pane is
// showing, and what state that file is in".
//
// Four facts used to be derived inline in `SlidePanelViewer` (`statusFile`,
// `statusIsDirty`, `lspRunning`, `cursorPos`) to paint a status strip UNDER every
// editor, while the global footer knew nothing about the editor at all. Two
// status bars, two derivations of one fact - which is how they drift. The
// derivation lives here now and both surfaces read it: the editor host feeds the
// caret in through `reportCursor` (its `onCursorChange`), and the footer renders
// the path, the language, the server state and the mode hints from it.
//
// Multi-pane: everything is read from the FOCUSED pane (`focusedPaneId`), the
// same pane Ctrl+W and Ctrl+Tab act on. One footer cannot describe four panes,
// and the focused one is the pane the user is typing in.
//
// The pure helpers (`editorPathLabel`, `languageFor`) live here rather than in
// the component because the tab strip and the footer need the same two answers,
// and a component cannot import them back out of a module that imports this hook.
import { useMemo } from 'react';
import { create } from 'zustand';
import { useStore } from '../store';
import { useHaruStore } from '../store/haruStore';
import { useLspStore } from '../lib/lsp/lspStore';
import { extForName } from '../lib/editor/editorPaths';
import { reconcilePanes } from '../store/terminalStore';
import type { LspServerStatus } from '../lib/lsp/lspStore';
import type { SlidePaneState } from '../store/types';

/** A workbench tab, as the tab strip and the viewer consume it. */
export interface EditorTab {
  path: string;
  name: string;
  kind: string;
  content?: string;
}

/** A caret position, as Monaco reports it (1-based, like monaco's own). */
export interface EditorCursor {
  line: number;
  column: number;
}

/** A language's name plus the swatch colour the tab strip dots it with. */
export interface EditorLanguage {
  label: string;
  color: string;
}

/**
 * Theme-independent language palette - the one documented exception to "every
 * style is a `var(--*)`" (guide section 2): a language's colour is an identity,
 * not a theme decision, and it travels with the syntax-highlighting palettes.
 * Chrome that is *about the workspace* still paints from tokens; only this
 * swatch does not, which is why the footer uses the label without the colour.
 */
const LANGUAGE_SWATCHES: Record<string, EditorLanguage> = {
  ts:   { label: 'TypeScript', color: '#3178c6' },
  tsx:  { label: 'TypeScript', color: '#3178c6' },
  js:   { label: 'JavaScript', color: '#f7df1e' },
  jsx:  { label: 'JavaScript', color: '#f7df1e' },
  rs:   { label: 'Rust',       color: '#ea5a1b' },
  py:   { label: 'Python',     color: '#3776ab' },
  json: { label: 'JSON',       color: '#7be0a3' },
  md:   { label: 'Markdown',   color: '#0891b2' },
  css:  { label: 'CSS',        color: '#1572b6' },
  html: { label: 'HTML',       color: '#e34f26' },
  htm:  { label: 'HTML',       color: '#e34f26' },
  yaml: { label: 'YAML',       color: '#cb171e' },
  yml:  { label: 'YAML',       color: '#cb171e' },
  sql:  { label: 'SQL',        color: '#3a9bdc' },
};

/** Language name + swatch for a file name. Unknown extensions name themselves. */
export function languageFor(name: string): EditorLanguage {
  const ext = extForName(name);
  return LANGUAGE_SWATCHES[ext] ?? { label: ext.toUpperCase() || 'TEXT', color: 'var(--text-muted)' };
}

/**
 * Project-relative label for a file path. An absolute path in a tab strip is
 * mostly noise - the leading `C:/Users/<you>/dev/...` is identical on every tab
 * - so the label is relative to the project root and the absolute path lives in
 * the tooltip. Falls back to the bare file name outside a project, and never
 * returns an empty string for a real path.
 */
export function editorPathLabel(path: string, root: string | undefined): string {
  if (!root) {
    const parts = path.split(/[\\/]/);
    return parts[parts.length - 1] || path;
  }
  const norm = (p: string) => p.replace(/\\/g, '/').replace(/\/+$/, '');
  const rel = norm(path).slice(norm(root).length + 1);
  return rel && !rel.startsWith('/') ? rel : norm(path);
}

/**
 * The focused pane's caret, in a store of its own rather than in either
 * component's state.
 *
 * The editor host reports positions for EVERY pane (one editor per pane, so all
 * of them are live) while the footer is the only surface that shows one. Module
 * state is what makes "the reporter and the reader are different components"
 * work at all; a `useState` inside the reporter would be invisible to the
 * footer. A `null` position clears nothing - the record is matched against the
 * focused pane's active path on read, so a stale caret hides itself instead of
 * showing another file's line number.
 */
interface CursorRecord {
  paneId: string;
  path: string;
  line: number;
  column: number;
}

const useEditorCursorStore = create<{
  record: CursorRecord | null;
  report: (paneId: string, path: string, pos: EditorCursor | null) => void;
}>()((set) => ({
  record: null,
  report: (paneId, path, pos) => {
    if (!pos) return;
    // Only the focused pane's caret is a status fact. A background pane swaps
    // models on its own schedule and reports a position for a file nobody is
    // looking at; recording it would put that line number under another path.
    if (useStore.getState().focusedPaneId !== paneId) return;
    set((s) => (
      s.record && s.record.paneId === paneId && s.record.path === path
        && s.record.line === pos.line && s.record.column === pos.column
        ? s
        : { record: { paneId, path, line: pos.line, column: pos.column } }
    ));
  },
}));

/**
 * The focused pane's caret as a plain snapshot. Commands (bookmarks, agent
 * context) need the same record the status bar reads but cannot call a hook.
 */
export function getActiveEditorCursor(): { path: string; line: number; column: number } | null {
  const record = useEditorCursorStore.getState().record;
  if (!record) return null;
  // The record outlives the tab; only treat it as current when it still belongs
  // to the focused tab. Otherwise Ctrl+Alt+K would bookmark the previous file.
  const active = useStore.getState().slidePanelActiveTab;
  if (!active) return null;
  const norm = (p: string) => p.replace(/\\/g, '/').toLowerCase();
  if (norm(record.path) !== norm(active)) return null;
  return { path: record.path, line: record.line, column: record.column };
}

/** Test-only escape hatch: forgets the recorded caret. */
export function _resetEditorCursor(): void {
  useEditorCursorStore.setState({ record: null });
}

export interface EditorStatus {
  /** Reconciled pane layout - the editor host renders its panes from this. */
  panes: SlidePaneState[];
  /** Tabs of the current project; the store also holds a restored other one. */
  visibleTabs: EditorTab[];
  /** Active tab of the focused pane, or null when nothing is open. */
  tabId: string | null;
  /** A `view:*` tab is a panel, not a file: no path, no language, no server. */
  isViewTab: boolean;
  /** Absolute path of the active FILE tab, else null. */
  path: string | null;
  /** File name, else ''. */
  name: string;
  /** Tab kind (`text` / `view` / `image` / ...), else ''. */
  kind: string;
  /** Project-relative label; '' for a view tab or nothing open. */
  displayName: string;
  /** Language of the active file tab, else null. */
  language: EditorLanguage | null;
  /** The active file has unsaved edits. */
  isDirty: boolean;
  /** Caret in the focused pane's active file, when one has been reported. */
  cursor: EditorCursor | null;
  /**
   * Language-server state for THIS file's language, and nothing else. Empty
   * when no server is registered for it, which is what lets the footer render
   * no server chip at all instead of a permanently grey circle.
   */
  lspStatuses: LspServerStatus[];
  /** Report a pane's caret. The editor host's `onCursorChange` goes here. */
  reportCursor: (paneId: string, path: string, pos: EditorCursor | null) => void;
}

/**
 * The editor status selector. One call, both surfaces:
 *
 *   const { panes, visibleTabs, tabId, reportCursor } = useEditorStatus();
 *
 * `reportCursor` is stable, so handing it to a pane costs nothing per render.
 */
export function useEditorStatus(): EditorStatus {
  const slidePanelTabs = useStore((s) => s.slidePanelTabs);
  const slidePanelActiveTab = useStore((s) => s.slidePanelActiveTab);
  const slidePanes = useStore((s) => s.slidePanes);
  const focusedPaneId = useStore((s) => s.focusedPaneId);
  const dirtyFiles = useStore((s) => s.dirtyFiles);
  const projectPath = useHaruStore((s) => s.currentProject?.path);
  const serverStatuses = useLspStore((s) => s.serverStatuses);
  const cursorRecord = useEditorCursorStore((s) => s.record);
  const reportCursor = useEditorCursorStore((s) => s.report);

  const visibleTabs: EditorTab[] = useMemo(() => (projectPath
    ? slidePanelTabs.filter(
        (t) =>
          t.path.replace(/\\/g, '/').startsWith(projectPath.replace(/\\/g, '/')) ||
          t.path.startsWith('view:'),
      )
    : slidePanelTabs), [slidePanelTabs, projectPath]);

  // Reconciled layout view: heals any out-of-band tab additions (raw store
  // writes elsewhere) without writing back during render.
  const panes: SlidePaneState[] = useMemo(
    () => reconcilePanes(slidePanes, visibleTabs.map((t) => t.path), focusedPaneId),
    [slidePanes, visibleTabs, focusedPaneId],
  );

  // Same fallback chain as Ctrl+W: the focused pane's own active tab, else the
  // store's global active (which tracks the focused pane), else nothing.
  const focusedPane = panes.find((p) => p.id === focusedPaneId) ?? panes[panes.length - 1];
  const tabId = focusedPane?.active ?? slidePanelActiveTab ?? null;

  const tab = tabId ? visibleTabs.find((t) => t.path === tabId) : undefined;
  const isViewTab = !!tabId && tabId.startsWith('view:');
  const path = tab && !isViewTab ? tab.path : null;
  const name = tab?.name ?? '';
  const kind = tab?.kind ?? '';
  const language = kind === 'text' ? languageFor(name) : null;
  const ext = kind === 'text' ? extForName(name) : '';
  // Scoped to this file's language on purpose: the strip this replaces read the
  // same extension, and a failure in a language you are not looking at belongs
  // to the Problems panel, not under this file's name.
  const serverStatus = ext ? serverStatuses.get(ext) : undefined;

  const cursor: EditorCursor | null =
    cursorRecord && cursorRecord.paneId === focusedPaneId && cursorRecord.path === tabId
      ? { line: cursorRecord.line, column: cursorRecord.column }
      : null;

  return {
    panes,
    visibleTabs,
    tabId,
    isViewTab,
    path,
    name,
    kind,
    displayName: path ? editorPathLabel(path, projectPath) : '',
    language,
    isDirty: !!path && dirtyFiles.includes(path),
    cursor,
    lspStatuses: serverStatus ? [serverStatus] : [],
    reportCursor,
  };
}
