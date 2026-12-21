// Monaco editor surface with per-path model cache, LSP wiring, dirty tracking
// and HARU theme sync. Replaces the CodeMirror TextTab.
//
// ONE instance per pane, mounted once and re-bound as the user changes tabs:
// @monaco-editor/react's `<Editor path>` keeps a model registry keyed by path
// and calls setModel() itself, so tab switching is a model swap on a live
// editor, never a second mount and never a `display: none` host. Everything
// that belongs to a FILE therefore lives in `useEditorTabStore` keyed by path
// (see store/index.ts) or in a path-keyed ref map - nothing may live in plain
// component state, or it would silently become the previous tab's value on the
// first swap.
import { memo, useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import Editor, { type OnMount } from '@monaco-editor/react';
import { invoke } from '@tauri-apps/api/core';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import { useShallow } from 'zustand/react/shallow';
import {
  EyeIcon as ViewIcon,
  PencilSimpleIcon as PencilEdit01Icon,
  FloppyDiskIcon,
  CopyIcon as Copy01Icon,
  CheckIcon as Tick01Icon,
  GitDiffIcon as GitCompareIcon,
  ClockIcon as Clock01Icon,
} from '@phosphor-icons/react';
import { useStore, useEditorTabStore, DEFAULT_EDITOR_TAB, type EditorTabView } from '../../store';
import { getLspClient } from '../../lib/lsp/lspClient';
import { useLspStore, type LspDiagnostic } from '../../lib/lsp/lspStore';
import {
  monaco,
  ensureMonacoTheme,
  registerLspProviders,
  languageIdFor,
  extForName,
  pathToUri,
  openedPaths,
  activeHaruThemeName,
  applyHaruTheme,
  buildEditorOptions,
  isLargeFile,
} from '../../lib/editor/monacoSetup';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import { initEditorHarnessSync, notifyUserSave } from '../../lib/editor/editorHarnessSync';
import { initAgentDecorations, registerEditor, unregisterEditor } from '../../lib/editor/agentDecorations';
import {
  SELECTED_LINE_CLASS_NAME,
  expandSelectionRanges,
  wholeLineRange,
  wholeLineSpansForSelections,
  type SelectionRangeLike,
} from '../../lib/editor/lineSelection';
import { registerConflictEditor, unregisterConflictEditor } from '../../lib/editor/conflictDecorations';
import { useEditorSettings, selectEditorSettingsSnapshot } from '../../lib/editor/editorSettings';
import { pushLspTextEditsToModel, type LspTextEdit } from '../../lib/lsp/workspaceEdit';
import { useDocumentSymbols, invalidateSymbols, type DocumentSymbolNode } from '../../hooks/useDocumentSymbols';
import { gitBlame, gitDiff, type GitBlameEntry } from '../../lib/api/git';
import { scmPreviousRevision } from '../../lib/api/scm';
import { useScmStore } from '../../agent-window/scm/scmStore';
import { useAgentWindowStore } from '../../agent-window/agentStore';
import { openAgentWindow } from '../../lib/windowAgent';
import GitLensHistoryDrawer, { type GitLensDrawerRequest } from './GitLensDrawer';
import { readFile, sandboxRoot } from '../../lib/api/files';
import { useDebugStore } from '../../store/debugStore';
import { useConflictStore } from '../../store/conflictStore';
import { bookmarkLinesFor, useBookmarkStore } from '../../store/bookmarkStore';
import { aiEditRun, type EditorAiKind } from '../../lib/api/editorAi';
import { Loader } from '../../packages/motion';
import EditorContextMenu from './EditorContextMenu';
import EditorConflictPrompt from './EditorConflictPrompt';
import EditorDiffView from './EditorDiffView';
import EditorFindUsages from './EditorFindUsages';
import InlineAssistant from './InlineAssistant';
import { collectReferences, symbolAt, type UsageGroup } from './findUsages';
import {
  changedLineMarks,
  gitDiffUnavailable,
  headTextFromDiff,
  NO_CHANGED_LINES,
  type ChangedLineMarks,
  type HeadTextFailure,
} from './gitDiffSource';
import { usePrefersReducedMotion } from '../../packages/motion';
import './blame-gutter.css';
import './editor-hover.css';
import './editor-overlays.css';
import './editor-changes.css';
import '../debug/breakpoint.css';
import './bookmark.css';
import './inline-assistant.css';

// Bootstrap singletons once per module load (idempotent)
initEditorHarnessSync();
initAgentDecorations();

// -- Module-level flush-callback registry for disposeMonacoForPath ------------
const pendingFlushCallbacks = new Map<string, () => void>();
export function flushPendingDidChange(path: string): void {
  pendingFlushCallbacks.get(path)?.();
}

// Hot-exit write-back cadence. Long enough that a typing burst produces one
// persist write, short enough that a crash loses well under a second.
const HOT_EXIT_DEBOUNCE_MS = 600;

// Dev-only probe for the "restored tab paints every line on top of line 1"
// report. `MODE` is 'production' in a packaged build, so the whole probe folds
// away to one boolean there, and 'test' under the runner so CI output stays
// clean. Same gate as `LSP_DEBUG` in lib/lsp/lspStore.ts.
//
// It fires on a MODEL SWAP as well as on a reveal. The two are the two ways a
// file's view lines get recomputed from scratch, and a swap is now the ordinary
// way a tab becomes visible - so a swap that rendered collapsed would otherwise
// leave no trace here at all.
const EDITOR_METRICS_DIAG = import.meta.env.DEV && import.meta.env.MODE !== 'test';
const EMPTY_DIAGNOSTICS: LspDiagnostic[] = [];

interface EditorMenuAnchor {
  x: number;
  y: number;
  editor: monaco.editor.ICodeEditor;
}

interface AiRequestState {
  kind: EditorAiKind;
  path: string;
  language: string;
  code: string;
  range: monaco.Range;
  prompt?: string;
}

function detectExt(name: string): string {
  return (/\.([A-Za-z0-9]+)$/.exec(name)?.[1] ?? '').toLowerCase();
}

type BreadcrumbSymbol = DocumentSymbolNode;

function findCrumbChain(symbols: BreadcrumbSymbol[], line: number, depth: number): BreadcrumbSymbol[] {
  for (const s of symbols) {
    const start = s.range?.start.line;
    const end = s.range?.end?.line ?? start;
    if (start === undefined || end === undefined || line < start || line > end) continue;
    const children =
      depth < 3 && Array.isArray(s.children) && s.children.length > 0 ? findCrumbChain(s.children, line, depth + 1) : [];
    return [s, ...children];
  }
  return [];
}

function crumbColorForKind(kind: number): string {
  if (kind === 5 || kind === 10 || kind === 11 || kind === 23) return 'var(--accent-2, var(--info))';
  if (kind === 6 || kind === 9 || kind === 12) return 'var(--info, var(--accent))';
  if (kind === 7 || kind === 8 || kind === 13 || kind === 14) return 'var(--warning, var(--text-muted))';
  return 'var(--text-dim, var(--text-muted))';
}

/**
 * monaco measures glyph advances and line height exactly once, when the editor is
 * created, and that `fontInfo` drives every line's vertical offset and every
 * glyph's horizontal advance. A face that applies after that measurement is what
 * collapses all view lines onto line 1 - a re-measure is the only cure, so this
 * is deliberately defensive: nothing in here may be allowed to break a mount.
 */
function isEditorAlive(editor: monaco.editor.ICodeEditor): boolean {
  // After dispose() monaco nulls the editor's model, so "no model" is the
  // reliable "this editor is gone" signal. The old guard,
  // `editor.getModel()?.isDisposed()`, is `undefined` — falsy - for exactly that
  // case and so let the call fall through onto the dead editor, which monaco
  // answers with "Cannot read properties of undefined (reading 'handleResize')".
  const model = editor.getModel?.();
  return !!model && !model.isDisposed();
}

function remeasureEditorFonts(editor: monaco.editor.ICodeEditor | null): void {
  try {
    monaco.editor.remeasureFonts();
  } catch {
    /* no font service (headless, or already torn down) */
  }
  if (!editor) return;
  try {
    if (!isEditorAlive(editor)) return;
    // No-arg: re-measures the host from the live DOM. Passing an explicit size
    // makes layout() use it verbatim, which fights automaticLayout.
    editor.layout();
  } catch {
    /* editor already disposing */
  }
}

/**
 * Prints the three numbers that decide a collapsed-view report, and nothing
 * else. `viewLineHeight` is monaco's own answer, derived from two
 * `getTopForLineNumber` reads a whole 19 lines apart, so it is the quantity the
 * symptom is about and not a number this file chose. `fontsCheck` says whether
 * the face monaco is asking for is actually applied, and `viewLineTops` says
 * what monaco wrote onto the DOM - if the model says the metrics are fine and
 * the DOM tops are all equal, the fault is monaco's view model, not a font.
 *
 * Every read is optional-chained and the whole body is wrapped: a test double,
 * a half-torn-down editor or a host that has already been removed must never
 * turn a diagnostic into a crash.
 */
function reportEditorMetrics(editor: monaco.editor.ICodeEditor, phase: string, path: string): void {
  if (!EDITOR_METRICS_DIAG) return;
  try {
    if (!isEditorAlive(editor)) return;
    // `monaco.editor.EditorOption` is a numeric enum, and a partial monaco
    // double does not carry it at all - read it untyped and let `readOpt`
    // absorb the absence.
    const opt = monaco.editor.EditorOption as unknown as
      | { lineHeight?: number; fontSize?: number; fontFamily?: number }
      | undefined;
    const readOpt = (id: number | undefined): unknown =>
      typeof id === 'number'
        ? (editor.getOption as unknown as (k: number) => unknown)(id)
        : undefined;
    const top1 = editor.getTopForLineNumber(1);
    const top20 = editor.getTopForLineNumber(20);
    const family = String(readOpt(opt?.fontFamily) ?? 'JetBrains Mono');
    const primary = family.split(',')[0]?.trim().replace(/^['"]|['"]$/g, '') ?? '';
    const dom = editor.getDomNode() ?? null;
    const viewLines = dom?.querySelector('.view-lines') ?? null;
    const lineNodes = dom ? Array.from(dom.querySelectorAll<HTMLElement>('.view-line')) : [];
    const computed = viewLines ? window.getComputedStyle(viewLines) : null;
    const layout = editor.getLayoutInfo();
    console.log(
      '[haru:editor-metrics]',
      JSON.stringify({
        phase,
        path,
        'top(1)': top1,
        'top(20)': top20,
        viewLineHeight: (top20 - top1) / 19,
        contentHeight: editor.getContentHeight(),
        modelLines: editor.getModel()?.getLineCount() ?? 0,
        layout: { width: layout.width, height: layout.height },
        optLineHeight: readOpt(opt?.lineHeight),
        optFontSize: readOpt(opt?.fontSize),
        optFontFamily: family,
        // Not on ICodeEditor in 0.56 - read it off the live window instead.
        pixelRatio: typeof window === 'undefined' ? null : window.devicePixelRatio,
        fontsCheck: primary ? document.fonts?.check(`12px "${primary}"`) : null,
        viewLinesFontFamily: computed?.fontFamily ?? null,
        viewLinesLineHeight: computed?.lineHeight ?? null,
        viewLineTops: lineNodes.slice(0, 6).map((n) => n.style.top),
      }),
    );
  } catch (e) {
    console.log('[haru:editor-metrics] probe failed', e);
  }
}

// -- Git blame helpers --------------------------------------------------------

type BlameAgeClass = 'haru-blame-age-fresh' | 'haru-blame-age-recent' | 'haru-blame-age-month' | 'haru-blame-age-year' | 'haru-blame-age-old';

function blameAgeClass(authorTime: number | null | undefined, nowSec: number): BlameAgeClass {
  if (typeof authorTime !== 'number' || authorTime <= 0) return 'haru-blame-age-old';
  const days = (nowSec - authorTime) / 86_400;
  if (days < 1) return 'haru-blame-age-fresh';
  if (days < 7) return 'haru-blame-age-recent';
  if (days < 30) return 'haru-blame-age-month';
  if (days < 365) return 'haru-blame-age-year';
  return 'haru-blame-age-old';
}

function blameRelativeTime(ts: number | null | undefined): string {
  if (typeof ts !== 'number' || ts <= 0) return 'unknown time';
  const diffSec = Math.max(0, Math.floor(Date.now() / 1000 - ts));
  const units: Array<[number, string]> = [
    [31_536_000, 'year'],
    [2_592_000, 'month'],
    [604_800, 'week'],
    [86_400, 'day'],
    [3_600, 'hour'],
    [60, 'minute'],
  ];
  for (const [sec, name] of units) {
    if (diffSec >= sec) {
      const v = Math.floor(diffSec / sec);
      return `${v} ${name}${v > 1 ? 's' : ''} ago`;
    }
  }
  return 'just now';
}

function findBlameEntry(entries: GitBlameEntry[], line: number): GitBlameEntry | null {
  for (const e of entries) {
    // Backend ranges are inclusive and 0-based; convert to Monaco lines.
    const start = e.start_line + 1;
    const end = e.end_line + 1;
    if (line >= start && line <= end) return e;
  }
  return null;
}

/**
 * Send the blame card's click somewhere useful: the Git panel, which lists the
 * repository's commits. Reuses the `haru:open-git` channel AppShell already
 * listens on (AppShell.tsx:711-715) rather than inventing a second one.
 *
 * This is deliberately just "open Git": focusing the one commit needs a
 * selection channel the panel does not have yet, and faking one here would be
 * an affordance that looks like it works and does not.
 */
let latestBlameSha: string | null = null;

function openBlameCommit() {
  const settings = useEditorSettings.getState();
  const dir = sandboxRoot();
  if (settings.gitPrCommitNavigation && latestBlameSha && dir) {
    useScmStore.getState().openCommitInWorkspace(dir, latestBlameSha);
    useAgentWindowStore.getState().setView('scm');
    void openAgentWindow();
    return;
  }
  window.dispatchEvent(new CustomEvent('haru:open-git'));
}

/**
 * One changed-line mark.
 *
 * Three CSS-driven marks, no monaco colour anywhere: the `isWholeLine` wash on
 * the text, the brightened line number, and a band in the lines-decorations
 * gutter. The overview ruler is deliberately NOT used - its colour has to be a
 * literal, and a literal captured while one theme was active survives all
 * sixteen. The glyph margin is not used either, because blame age and
 * breakpoints already own it and a third dot there would misreport which
 * collection a dot belongs to.
 */
function changedLineDecoration(line: number, kind: 'added' | 'removed'): monaco.editor.IModelDeltaDecoration {
  const added = kind === 'added';
  return {
    range: new monaco.Range(line, 1, line, 1),
    options: {
      isWholeLine: true,
      className: added ? 'haru-changed-line' : 'haru-changed-line-removed',
      lineNumberClassName: added ? 'haru-changed-line-number' : 'haru-changed-line-removed-number',
      linesDecorationsClassName: added ? 'haru-changed-line-band' : 'haru-changed-line-band-removed',
      hoverMessage: {
        value: added
          ? 'Added on disk since the last commit'
          : 'Removed on disk since the last commit - the gap opens here',
      },
      stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
    } satisfies monaco.editor.IModelDecorationOptions,
  };
}

// -- Cursor / scroll view-state persistence (per path, localStorage) ------
const VIEWSTATE_VERSION = 1;
const VIEWSTATE_LRU_MAX = 200;
const viewStateLru = new Map<string, string>();

function viewStateKey(path: string): string {
  return `haru-monaco-viewstate:${path}`;
}

function touchViewStateLru(key: string): void {
  viewStateLru.delete(key);
  viewStateLru.set(key, key);
  while (viewStateLru.size > VIEWSTATE_LRU_MAX) {
    const oldest = viewStateLru.keys().next().value as string | undefined;
    if (!oldest || oldest === key) break;
    viewStateLru.delete(oldest);
    try {
      localStorage.removeItem(oldest);
    } catch {
      /* storage unavailable */
    }
  }
}

function restoreViewStateForPath(path: string): monaco.editor.ICodeEditorViewState | null {
  const key = viewStateKey(path);
  touchViewStateLru(key);
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { version?: number; state?: monaco.editor.ICodeEditorViewState } | null;
    if (parsed && parsed.version === VIEWSTATE_VERSION && parsed.state) return parsed.state;
  } catch {
    /* corrupted entry - ignore */
  }
  return null;
}

function persistViewStateForPath(path: string, state: monaco.editor.ICodeEditorViewState | null): void {
  const key = viewStateKey(path);
  touchViewStateLru(key);
  try {
    localStorage.setItem(key, JSON.stringify({ version: VIEWSTATE_VERSION, state }));
  } catch {
    /* storage unavailable */
  }
}

/** Plain-number view of an `ICodeEditorViewState`, for the path-keyed record in
 *  `useEditorTabStore`. The store is what the app reads; localStorage is what
 *  survives a restart. Both are fed from the same save. */
function viewRecordFor(editor: monaco.editor.ICodeEditor | null): EditorTabView {
  const pos = editor?.getPosition?.() ?? null;
  const scrollTop = (editor as unknown as { getScrollTop?: () => number } | null)?.getScrollTop?.() ?? 0;
  return {
    line: pos?.lineNumber ?? 1,
    column: pos?.column ?? 1,
    scrollTop: typeof scrollTop === 'number' && Number.isFinite(scrollTop) ? scrollTop : 0,
  };
}

/** Why a diff could not be built, in a sentence a user can act on. The
 *  `context-mismatch` case is the interesting one: it means the patch no longer
 *  matches the text on screen, which a user who just reverted a file will hit
 *  and needs told about rather than shown an empty diff. */
function diffFailureSentence(reason: HeadTextFailure): string {
  switch (reason) {
    case 'no-diff':
      return 'This file matches the last commit - there is nothing to compare.';
    case 'unavailable':
      return 'Git could not open a repository for this file.';
    case 'context-mismatch':
      return 'This file changed while the diff was being read. Reopen the diff to try again.';
    case 'out-of-range':
      return 'The diff does not line up with this file - reopen the diff to try again.';
    default:
      return 'Could not build a diff for this file.';
  }
}

interface MonacoEditorProps {
  path: string;
  name: string;
  content: string;
  /** The pane that owns this editor; used to route global editor commands. */
  paneId?: string;
  onCursorChange?: (pos: { line: number; column: number } | null) => void;
}

/**
 * Everything a real diff editor needs, captured when the diff was opened.
 *
 * `path` is part of the record rather than a separate flag so that changing
 * tabs LEAVES the diff by comparison, in the same render that swaps the model.
 * A `useEffect` that reset the flag would run after the swap and could blank
 * the incoming tab's editor for a frame; a comparison cannot.
 */
interface DiffSession {
  path: string;
  original: string;
  modified: string;
  added: number;
  removed: number;
  /**
   * Which text `modified` actually is. A buffer with unsaved edits cannot be
   * reverse-patched (git never saw those lines), so the diff falls back to the
   * file on disk and says so rather than pretending the buffer is committed.
   */
  modifiedNote: string | null;
}

interface UsagesState {
  path: string;
  symbol: string;
  groups: UsageGroup[];
  /** null while the server has not answered. */
  ok: boolean | null;
}

function MonacoEditor({ path, name, content, paneId, onCursorChange }: MonacoEditorProps) {
  const addNotification = useStore((s) => s.addNotification);
  const languageId = useMemo(() => languageIdFor(name), [name]);
  const ext = useMemo(() => extForName(name), [name]);
  const modelUri = useMemo(() => pathToUri(path), [path]);
  const reducedMotion = usePrefersReducedMotion();
  // Breakpoint store key is a normalized forward-slash absolute path.
  const normPath = useMemo(() => path.replace(/\\/g, '/'), [path]);
  const bpCount = useDebugStore((s) => s.breakpoints[normPath]?.length ?? 0);

  // -- Per-FILE state: the path-keyed store ---------------------------------
  // A model swap keeps this component mounted, so `useState` would hand the next
  // tab the previous one's dirty dot, breadcrumb chain and agent-write badge.
  // `DEFAULT_EDITOR_TAB` is a stable frozen object, so selecting it for an
  // unknown path is a no-op for React instead of a fresh literal per call.
  const tab = useEditorTabStore((s) => s.editorTabs[path] ?? DEFAULT_EDITOR_TAB);
  const dirty = tab.dirty;
  const saving = tab.saving;
  const copied = tab.copied;
  const editMode = tab.editMode;
  const crumbs = tab.crumbs;
  const agentRunId = tab.agentRunId;
  const hudEntry = tab.hudEntry;
  const hudTyping = tab.hudTyping;
  const hudGutterHover = tab.hudGutterHover;
  const patchTab = useEditorTabStore((s) => s.patchEditorTab);
  const patchEditorTabRef = useRef(patchTab);
  patchEditorTabRef.current = patchTab;

  // The dirty edge, in one place. It writes the per-file record and the
  // persisted `dirtyFiles` list together and only on a clean -> dirty
  // transition, so the handler that calls it on every keystroke stays
  // idempotent and the two can never drift apart. Idempotence is read out of
  // the record rather than a ref, which is what lets it survive a swap.
  const markTabDirty = (p: string) => {
    if (useEditorTabStore.getState().editorTabs[p]?.dirty) return;
    patchEditorTabRef.current(p, { dirty: true });
    useStore.getState().setFileDirty(p, true);
  };
  const markTabClean = (p: string) => {
    if (useEditorTabStore.getState().editorTabs[p]?.dirty === false) return;
    patchEditorTabRef.current(p, { dirty: false });
    useStore.getState().setFileDirty(p, false);
  };

  // Re-derivable from the model on every swap (see `onDidChangeModel`), so it
  // legitimately stays in component state: it describes the ATTACHED model, not
  // the tab.
  const [lineCount, setLineCount] = useState(0);
  // Bumped by `handleMount` so decoration effects can know the collections now
  // exist. Without it an LSP diagnostic that arrived before monaco finished
  // loading has nowhere to paint and is never re-applied.
  const [editorEpoch, setEditorEpoch] = useState(0);
  // The open menu's actions are all path-scoped (rename, format, add to chat),
  // so it is closed on a swap rather than kept per path - see the rebind effect.
  const [editorMenu, setEditorMenu] = useState<EditorMenuAnchor | null>(null);
  const [aiRequest, setAiRequest] = useState<AiRequestState | null>(null);
  const [aiResult, setAiResult] = useState<string | null>(null);
  const [aiError, setAiError] = useState<string | null>(null);
  const [aiLoading, setAiLoading] = useState(false);
  const [aiModel, setAiModel] = useState<string | null>(null);

  // -- Diff mode -----------------------------------------------------------
  // A MODE of this surface, not a second editor. `EditorDiffView` REPLACES the
  // file <Editor> in the same host box; nothing is ever mounted behind a
  // `display: none`, because a second monaco editor created in a 0x0 host is
  // born with degenerate font metrics that `layout()` cannot repair.
  const [diffSession, setDiffSession] = useState<DiffSession | null>(null);
  const [diffSideBySide, setDiffSideBySide] = useState(true);
  const [diffBusy, setDiffBusy] = useState(false);
  const inDiffMode = diffSession !== null && diffSession.path === path;

  // -- References list -----------------------------------------------------
  // Transient UI scoped to the file on screen, so it is closed by a tab change
  // the same way the context menu is: the record carries its path.
  const [usages, setUsages] = useState<UsagesState | null>(null);
  const usagesOpen = usages !== null && usages.path === path;

  // -- Changed-line marks --------------------------------------------------
  // The THIRD decoration collection (blame, breakpoints, this). The counts live
  // in a path-keyed map rather than in the per-file store because
  // `useEditorTabStore` is not this file's to extend, and a plain `number` here
  // would be the previous tab's count after the first swap - which is exactly
  // the failure this surface's whole state layout exists to prevent.
  const [changedCounts, setChangedCounts] = useState<Record<string, { added: number; removed: number }>>({});
  const [historyDrawer, setHistoryDrawer] = useState<GitLensDrawerRequest | null>(null);
  const changedForPath = changedCounts[path];

  // Which file the props currently name, and which file this surface has
  // finished binding. The model swap happens inside a PASSIVE effect in the
  // child <Editor>, i.e. before this component's own effects, so
  // `propsPathRef` is written during render and is already up to date by the
  // time monaco reports the swap; `boundPathRef` is the outgoing file.
  const propsPathRef = useRef(path);
  propsPathRef.current = path;
  const boundPathRef = useRef(path);
  // The path the current editor INSTANCE is registered with in
  // `agentDecorations`. Tracked so a re-registration is idempotent: that
  // registry keys decorations by editor and re-applying a lock to the same
  // instance would orphan the first decoration set, which nothing can remove.
  const registeredPathRef = useRef<string | null>(null);

  // -- Path-keyed HOT data -------------------------------------------------
  // Deliberately ref-held Maps rather than store state: this is the live buffer
  // text, and routing it through React state would re-render the surface and
  // rebuild the record on every keystroke - the exact mistake the dirty edge in
  // `onDidChangeModelContent` exists to avoid. Keyed by path, so it survives a
  // model swap; it dies with the editor.
  const liveBuffersRef = useRef(new Map<string, string>());
  // The hot-exit latch, per file: once a file's buffer has moved, no later
  // `content` value may reach model.setValue and bounce back through onChange.
  // A model swap must NOT reset it, or returning to a file that has unsaved
  // edits would let a hydration pass clobber them.
  const userOwnedPathsRef = useRef(new Set<string>());
  const lspVersionsRef = useRef(new Map<string, number>());
  const cursorLinesRef = useRef(new Map<string, number>());
  const hotExitTimersRef = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const viewStateTimersRef = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const saveInFlightRef = useRef(new Set<string>());

  // -- Document symbols (shared hook; breadcrumbs are one consumer) --
  const { symbols: docSymbols } = useDocumentSymbols(path, true);
  const docSymbolsRef = useRef(docSymbols);
  docSymbolsRef.current = docSymbols;

  // -- Git blame settings (standalone persisted store) --
  const gitBlameOn = useEditorSettings((s) => s.gitBlame);
  const gitBlameHudOn = useEditorSettings((s) => s.gitBlameHud);
  const gitInlineBlameOn = useEditorSettings((s) => s.gitInlineBlame);
  const gitCommitHoverOn = useEditorSettings((s) => s.gitCommitHover);
  const gitUncommittedGutterOn = useEditorSettings((s) => s.gitUncommittedGutter);
  const gitFileHistoryOn = useEditorSettings((s) => s.gitFileHistory);
  const minimapOn = useEditorSettings((s) => s.minimap);
  const toggleMinimap = useEditorSettings((s) => s.toggleMinimap);

  // The persisted editor settings, as one object. Selecting the slice rather
  // than each field keeps a re-render to exactly the settings that changed, and
  // gives buildEditorOptions a single source of truth.
  const editorSettings = useEditorSettings(useShallow(selectEditorSettingsSnapshot));
  const diagnostics = useLspStore((s) => s.diagnostics.get(modelUri) ?? EMPTY_DIAGNOSTICS);

  // One object, so a settings change reaches the editor as a new options
  // identity. @monaco-editor/react calls editor.updateOptions() on identity
  // change, and buildEditorOptions is the only place these values are shaped.
  // The agent lock is OR-ed in so a live harness write can never be unlocked by
  // a settings change landing mid-flight.
  //
  // `largeFile` is derived from the ATTACHED model (line count) and the tab's
  // text, so it only flips once per file: past the threshold the editor keeps
  // the cheap decorations and drops the expensive ones (see buildEditorOptions).
  const largeFile = isLargeFile(lineCount, content.length);
  const editorOptions = useMemo(
    () =>
      buildEditorOptions({
        settings: editorSettings,
        readOnly: !editMode || agentRunId !== null,
        reducedMotion,
        glyphMargin: gitBlameOn || bpCount > 0,
        largeFile,
      }),
    [editorSettings, editMode, agentRunId, reducedMotion, gitBlameOn, bpCount, largeFile],
  );

  const editorRef = useRef<monaco.editor.IStandaloneCodeEditor | null>(null);
  const vimStatusRef = useRef<HTMLDivElement | null>(null);
  const vimRef = useRef<{ dispose: () => void } | null>(null);
  const didChangeTimersRef = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const blameEntriesRef = useRef<GitBlameEntry[]>([]);
  const blameDecorationsRef = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  const inlineBlameDecorationsRef = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  // Breakpoints get their own collection so blame refreshes never clobber them.
  const bpDecorationsRef = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  // Bookmarks have the same contract: a separate collection and a separate
  // subscription, so saving a file or moving the caret cannot clear them.
  const bookmarkDecorationsRef = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  // …and so do the changed-line marks, which are refreshed on a completely
  // different cadence (a git call, not a caret move) than either of the other
  // two.
  const changedDecorationsRef = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  // Selected-line paint: its own collection for the same reason as the others
  // above — it refreshes on every cursor/selection move, and must never erase
  // blame, breakpoints, changed-line or bookmark marks.
  const selectionDecorationsRef = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  // Last span signature actually set, so a caret move that changes nothing
  // covered does not churn the collection (and a keystroke's cursor event +
  // content microtask do not set twice). Reset on mount and on model swap,
  // where the collection's contents do not carry over.
  const selectionPaintSignatureRef = useRef<string | null>(null);
  // Error Lens. Its own collection for the same reason as the other three:
  // diagnostics arrive on the LSP's cadence and must not erase blame or
  // breakpoints.
  const diagnosticsDecorationsRef = useRef<monaco.editor.IEditorDecorationsCollection | null>(null);
  const changedLinesRef = useRef<ChangedLineMarks>(NO_CHANGED_LINES);
  const changedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Written by the breakpoint effect, called by `handleMount` — see there for
  // why the first commit cannot do it.
  const applyBpsRef = useRef<() => void>(() => {});
  // Same mount-time contract for bookmarks.
  const applyBookmarksRef = useRef<() => void>(() => {});
  const blameTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const hudTypingTimersRef = useRef(new Map<string, ReturnType<typeof setTimeout>>());
  const hudScrollRafRef = useRef<number | null>(null);
  const gitBlameOnRef = useRef(gitBlameOn);
  gitBlameOnRef.current = gitBlameOn;
  const roRef = useRef<ResizeObserver | null>(null);
  const settleRafRef = useRef<number | null>(null);
  // The two frames the reveal recovery waits out. Cancelled on unmount: the
  // ResizeObserver outlives a closing tab and would otherwise lay out an
  // editor that is already gone.
  const revealRafRef = useRef<number[] | null>(null);
  // This is the panel-managed box, rather than Monaco's internal DOM.  In a
  // packaged WebView2 build Monaco can mount before react-resizable-panels has
  // committed its final dimensions; observing the internal node preserves that
  // stale (often half-width) viewport indefinitely.
  const editorHostRef = useRef<HTMLDivElement | null>(null);
  // Per-editor subscriptions, disposed with the surface. The array is
  // REPLACED on every mount (a mode switch can remount the file editor), which
  // is why anything registered here must be registered inside `handleMount`.
  const menuDisposablesRef = useRef<monaco.IDisposable[]>([]);
  // The one frame the swap's relayout/re-measure is deferred by, cancelled on
  // unmount so a closing pane cannot lay out a disposed editor.
  const swapRafRef = useRef<number | null>(null);
  // The panel-toggle layout subscription, torn down with the editor.
  const layoutUnsubRef = useRef<(() => void) | null>(null);
  // `onCursorChange` is a prop and the status bar's handler closes over the
  // pane; the model-swap effect needs the newest one without re-subscribing.
  const onCursorChangeRef = useRef(onCursorChange);
  onCursorChangeRef.current = onCursorChange;
  // Ctrl+S is registered once per mount but must call the newest save(), which
  // closes over the current `content` fallback and the current path-scoped
  // helpers - a captured first-render closure would save stale content.
  const saveRef = useRef<(text?: string) => Promise<void>>(async () => {});
  // The newest text for the bound file, for callers that outlive a render (the
  // changed-line refresh, the diff opener).
  const contentRef = useRef(content);
  contentRef.current = content;

  // Whole-line paint behind the character selection. Monaco's `.selected-text`
  // pieces stop at the last selected glyph, so a fully selected line ended
  // mid-row; lines the selection covers completely additionally get one
  // `isWholeLine` decoration each (spans merged), which Monaco renders at
  // `left:0;width:100%` per view line — edge to edge when wrapped, and
  // following horizontal scroll on a long line. Partial lines get nothing:
  // `wholeLineSpansForSelections` never promotes them. The model selection is
  // untouched, so copy/cut stay exact. Active vs idle colour is CSS's job
  // (`.focused` in editor-overlays.css), not this sync's.
  const syncSelectedLineDecorations = useCallback(() => {
    const editor = editorRef.current;
    const collection = selectionDecorationsRef.current;
    if (!editor || !collection || !isEditorAlive(editor)) return;
    try {
      const model = editor.getModel();
      if (!model || model.isDisposed()) {
        selectionPaintSignatureRef.current = null;
        collection.clear();
        return;
      }
      const selections = editor.getSelections?.() ?? [];
      const ranges: SelectionRangeLike[] =
        selections.length > 0
          ? selections
          : editor.getSelection()
            ? [editor.getSelection() as SelectionRangeLike]
            : [];
      const spans = wholeLineSpansForSelections(model, ranges);
      const signature = spans.map((s) => `${s.startLineNumber}-${s.endLineNumber}`).join(',');
      if (signature === selectionPaintSignatureRef.current) return;
      selectionPaintSignatureRef.current = signature;
      collection.set(
        spans.map((span) => ({
          range: new monaco.Range(span.startLineNumber, 1, span.endLineNumber, 1),
          options: {
            isWholeLine: true,
            className: SELECTED_LINE_CLASS_NAME,
            stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
          } satisfies monaco.editor.IModelDecorationOptions,
        })),
      );
    } catch {
      /* the collection died with its editor */
    }
  }, []);
  const syncSelectedLineDecorationsRef = useRef(syncSelectedLineDecorations);
  syncSelectedLineDecorationsRef.current = syncSelectedLineDecorations;

  ensureMonacoTheme();

  // -- Registration with the agent-decorations singleton --------------------
  // `agentDecorations` keys its decoration bookkeeping by editor INSTANCE and
  // calls `deltaDecorations` / `updateOptions` on every registered instance when
  // a lock is released. A disposed instance in that registry is therefore a
  // crash, not a leak - and the registry outlives the surface, because
  // `unregisterEditor` only runs where this file runs it. The merge-conflict
  // registry below is keyed the same way and unregisters in the same four places.
  const registerBoundEditor = useCallback((p: string, editor: monaco.editor.IStandaloneCodeEditor) => {
    if (registeredPathRef.current === p && editorRef.current === editor) return;
    registerEditor(p, editor);
    // Same bookkeeping for merge conflicts: the conflict registry keys its
    // decorations by editor INSTANCE and calls `deltaDecorations` on every
    // registered one, so a disposed instance left in there is a crash.
    registerConflictEditor(p, editor);
    registeredPathRef.current = p;
  }, []);
  const unregisterBoundEditor = useCallback(() => {
    const editor = editorRef.current;
    if (!editor || registeredPathRef.current === null) {
      editorRef.current = null;
      return;
    }
    // Both calls below are registry operations: `unregisterEditor` deletes by
    // identity and never touches the editor, so this is safe even when the
    // editor has already been disposed by the library's unmount cleanup.
    unregisterEditor(registeredPathRef.current, editor);
    unregisterConflictEditor(registeredPathRef.current, editor);
    registeredPathRef.current = null;
    editorRef.current = null;
  }, []);

  // -- Model hydration -------------------------------------------------------
  // A model is seeded from `defaultValue` exactly once, when @monaco-editor/react
  // creates it, and it is created a microtask after mount (loader.init()) - so
  // a tab restored with no content would be born empty and stay that way, the
  // user having to re-open the file to see anything. This runs from BOTH sides
  // of that gap: at mount (the model exists, the content may not) and on every
  // `content` change (the content exists, the model may not). It never writes
  // over a buffer that is not empty, and never over one the user has edited:
  // while the path is dirty the model is the only truth.
  //
  // Under model swapping this doubles as the swap-time backfill: the effect's
  // deps change with the path, and it runs AFTER the child's setModel, so a tab
  // swapped into an empty model still gets seeded. The two guards that matter on
  // a swap are the per-file user-owned latch and the dirty check - a model that
  // is already holding text is never touched, so returning to a tab with unsaved
  // edits cannot lose them.
  const hydrateFromContent = useCallback(() => {
    if (userOwnedPathsRef.current.has(path)) return; // the buffer has moved - never seed again
    if (!content) return;
    const model = monaco.editor.getModel(monaco.Uri.parse(modelUri));
    if (!model || model.isDisposed()) return;
    if (useStore.getState().dirtyFiles.includes(path)) return;
    if (model.getValue() !== '') return; // already holding text - never clobber
    model.setValue(content);
    liveBuffersRef.current.set(path, content);
    setLineCount(model.getLineCount());
  }, [content, modelUri, path]);


  const hydrateFromContentRef = useRef(hydrateFromContent);
  hydrateFromContentRef.current = hydrateFromContent;

  useEffect(() => {
    hydrateFromContentRef.current();
  }, [content, modelUri]);

  // Hot exit: the tab's stored text is what the persist layer writes, so the
  // live buffer has to reach it - debounced, or every keystroke would serialize
  // the whole tab list to localStorage. The value is taken from the change
  // handler rather than the editor so the flush still works during teardown.
  //
  // PER PATH, because a model swap tears the binding down without unmounting:
  // the debounce is keyed so a file the user is leaving flushes immediately
  // instead of sitting in a timer that the next file's keystrokes would cancel.
  // Without that, typing in A, switching to B and closing the window inside
  // 600 ms would lose A's edits even though they are still in monaco.
  const flushHotExit = useCallback((p: string) => {
    const pending = hotExitTimersRef.current.get(p);
    if (pending) { clearTimeout(pending); hotExitTimersRef.current.delete(p); }
    const st = useStore.getState();
    if (!st.dirtyFiles.includes(p)) return;
    const value = liveBuffersRef.current.get(p);
    if (value === undefined) return;
    const current = (st.slidePanelTabs as { path: string; content?: string }[] | undefined)
      ?.find((t) => t.path === p)?.content;
    if (current === value) return;
    st.setSlidePanelTabContent(p, value);
  }, []);
  const flushHotExitRef = useRef(flushHotExit);
  flushHotExitRef.current = flushHotExit;

  const scheduleHotExit = useCallback((p: string) => {
    const pending = hotExitTimersRef.current.get(p);
    if (pending) clearTimeout(pending);
    hotExitTimersRef.current.set(p, setTimeout(() => {
      hotExitTimersRef.current.delete(p);
      flushHotExitRef.current(p);
    }, HOT_EXIT_DEBOUNCE_MS));
  }, []);

  const scheduleHotExitRef = useRef(scheduleHotExit);
  scheduleHotExitRef.current = scheduleHotExit;

  // Every path this surface ever touched, so teardown can flush all of them
  // (and only the ones with a pending debounce actually do any work).
  const flushAllHotExit = useCallback(() => {
    for (const p of [...hotExitTimersRef.current.keys()]) flushHotExitRef.current(p);
  }, []);

  useEffect(() => () => { flushAllHotExit(); }, [flushAllHotExit]);

  // The document announcement is keyed by PATH, not by content. `openedPaths`
  // is the latch and the live model is the text:
  //
  //  - depending on `content` re-ran this effect on every keystroke;
  //  - and it announced the prop's text, which is stale exactly when it matters
  //    - a restored tab (hot exit) or an agent write already put newer text in
  //    the model, and the server would then hold the old text until the next
  //    debounced didChange, or forever if the tab was never edited.
  const announceOpenDocument = useCallback(() => {
    if (!ext) return;
    registerLspProviders(languageId, ext);
    if (openedPaths.has(path)) return;
    openedPaths.add(path);
    const model = monaco.editor.getModel(monaco.Uri.parse(modelUri));
    const text = model && !model.isDisposed() ? model.getValue() : contentRef.current;
    void getLspClient().didOpen(ext, modelUri, text);
  }, [ext, languageId, modelUri, path]);

  useEffect(() => {
    announceOpenDocument();
  }, [announceOpenDocument]);

  // Error Lens: one short message at the end of a line carrying an error or
  // warning. One per line, highest severity wins, capped so a generated file
  // cannot paint thousands of decorations.
  useEffect(() => {
    const editor = editorRef.current;
    const collection = diagnosticsDecorationsRef.current;
    if (!editor || !collection) return;
    if (!editorSettings.errorLens) {
      collection.clear();
      return;
    }
    const model = editor.getModel();
    if (!model) return;
    const lineCount = model.getLineCount();
    const byLine = new Map<number, { severity: number; message: string }>();
    for (const diagnostic of diagnostics) {
      const severity = diagnostic.severity ?? 3;
      if (severity > 2) continue;
      const line = diagnostic.range?.start?.line;
      if (!Number.isInteger(line) || line < 0 || line >= lineCount) continue;
      const previous = byLine.get(line);
      if (!previous || severity < previous.severity) {
        byLine.set(line, { severity, message: diagnostic.message });
      }
    }
    collection.set(
      [...byLine.entries()].slice(0, 200).map(([line, diagnostic]) => {
        // `after` inserts at the range's end, so the range must be the end of
        // the line's text - anchoring at column 1 would paint the message over
        // the first token instead of trailing the line.
        const column = model.getLineMaxColumn(line + 1);
        return {
          range: new monaco.Range(line + 1, column, line + 1, column),
          options: {
            after: {
              content: `  ${diagnostic.message.split('\n')[0].slice(0, 160)}`,
              inlineClassName:
                diagnostic.severity === 1
                  ? 'haru-error-lens haru-error-lens--error'
                  : 'haru-error-lens haru-error-lens--warning',
            },
            hoverMessage: { value: diagnostic.message },
          },
        };
      }),
    );
  }, [diagnostics, editorSettings.errorLens, editorEpoch, modelUri]);

  const updateCrumbs = (p: string) => {
    const chain = findCrumbChain(docSymbolsRef.current, (cursorLinesRef.current.get(p) ?? 1) - 1, 1);
    const next = chain
      .map((s) => ({ name: s.name ?? '', line: s.range?.start.line ?? 0, kind: s.kind ?? 0 }))
      .filter((c) => c.name.length > 0);
    // The caret moves on every keystroke, and `next` is always a fresh array, so
    // an unconditional write re-rendered this whole surface (header,
    // breadcrumbs, blame HUD) once per character. `patchEditorTab` drops a
    // patch that changes nothing by value, so the store bails out of the render
    // entirely when the chain is unchanged.
    patchEditorTabRef.current(p, { crumbs: next });
  };
  const updateCrumbsRef = useRef(updateCrumbs);
  updateCrumbsRef.current = updateCrumbs;

  // Recompute breadcrumbs whenever shared symbols arrive or change.
  useEffect(() => {
    updateCrumbsRef.current(path);
  }, [docSymbols, path]);

  const sendDidChange = (p: string) => {
    const curExt = extForName(p);
    const uri = pathToUri(p);
    if (!curExt || !openedPaths.has(p)) return;
    const version = (lspVersionsRef.current.get(p) ?? 1) + 1;
    lspVersionsRef.current.set(p, version);
    void getLspClient().didChange(curExt, uri, liveBuffersRef.current.get(p) ?? '', version);
  };
  const sendDidChangeRef = useRef(sendDidChange);
  sendDidChangeRef.current = sendDidChange;

  // Stable identity on purpose. @monaco-editor/react holds the change listener in
  // a useEffect keyed on the onChange prop, so a new function on every render
  // disposed and re-subscribed model.onDidChangeModelContent every render. Every
  // input here is already a ref, so the empty dep list is the whole story - and
  // the bound path is read from a ref for the same reason it must not be a dep.
  const handleChange = useCallback((value?: string) => {
    const p = propsPathRef.current;
    liveBuffersRef.current.set(p, value ?? '');
    const pending = didChangeTimersRef.current.get(p);
    if (pending) clearTimeout(pending);
    didChangeTimersRef.current.set(p, setTimeout(() => {
      didChangeTimersRef.current.delete(p);
      sendDidChangeRef.current(p);
    }, 200));
  }, []);

  // -- Git blame gutter + sticky HUD ----------------------------------------
  const clearBlameDecorations = () => {
    blameEntriesRef.current = [];
    try {
      blameDecorationsRef.current?.clear();
      inlineBlameDecorationsRef.current?.clear();
    } catch {
      /* collection already disposed with its editor */
    }
  };

  const updateHudForCursor = (p: string) => {
    const ed = editorRef.current;
    const pos = ed?.getPosition();
    if (!pos) {
      patchEditorTabRef.current(p, { hudEntry: null });
      inlineBlameDecorationsRef.current?.clear();
      return;
    }
    const entry = findBlameEntry(blameEntriesRef.current, pos.lineNumber);
    latestBlameSha = entry?.sha ?? null;
    patchEditorTabRef.current(p, {
      hudEntry: entry,
    });
    const settings = useEditorSettings.getState();
    const inlineCol = inlineBlameDecorationsRef.current;
    if (inlineCol && ed && isEditorAlive(ed)) {
      if (settings.gitInlineBlame && settings.gitBlame && entry) {
        const model = ed.getModel();
        const maxCol = model ? model.getLineMaxColumn(pos.lineNumber) : 1;
        const who = entry.author?.trim() || 'Unknown';
        const when = blameRelativeTime(entry.author_time);
        const msg = entry.summary?.trim() || 'Committed change';
        const shortMsg = msg.length > 48 ? `${msg.slice(0, 45)}…` : msg;
        inlineCol.set([
          {
            range: new monaco.Range(pos.lineNumber, maxCol, pos.lineNumber, maxCol),
            options: {
              after: {
                content: `   ${who}, ${when} · ${shortMsg}`,
                inlineClassName: 'haru-inline-blame-text',
              },
              ...(settings.gitCommitHover
                ? {
                    hoverMessage: {
                      value: `**${who}** · ${when} (\`${entry.sha.slice(0, 7)}\`)\n\n${msg}`,
                    },
                  }
                : {}),
              stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
            },
          },
        ]);
      } else {
        inlineCol.clear();
      }
    }
  };
  const updateHudForCursorRef = useRef(updateHudForCursor);
  updateHudForCursorRef.current = updateHudForCursor;

  const hideHudWhileTyping = (p: string) => {
    patchEditorTabRef.current(p, { hudTyping: true });
    const pending = hudTypingTimersRef.current.get(p);
    if (pending) clearTimeout(pending);
    hudTypingTimersRef.current.set(p, setTimeout(() => {
      hudTypingTimersRef.current.delete(p);
      patchEditorTabRef.current(p, { hudTyping: false });
    }, 600));
  };
  const hideHudWhileTypingRef = useRef(hideHudWhileTyping);
  hideHudWhileTypingRef.current = hideHudWhileTyping;

  const applyBlame = async () => {
    const ed = editorRef.current;
    const p = propsPathRef.current;
    if (!ed || !isEditorAlive(ed) || !gitBlameOnRef.current) return;
    try {
      // Rejects outside a git repo ? caught below ? gutter silently off.
      const entries = await gitBlame(p);
      if (!gitBlameOnRef.current || propsPathRef.current !== p) return;
      if (!Array.isArray(entries) || entries.length === 0) {
        clearBlameDecorations();
        return;
      }
      blameEntriesRef.current = entries;
      const nowSec = Date.now() / 1000;
      // Breakpoints own the gutter dot on their lines - skip blame dots there
      // by splitting each blame range into contiguous non-breakpoint runs.
      const bpLines = new Set(
        (useDebugStore.getState().breakpoints[p.replace(/\\/g, '/')] ?? []).map((e) => e.line + 1),
      );
      // Collection is created once per editor mount (see handleMount).
      const decos: monaco.editor.IModelDeltaDecoration[] = [];
      for (const e of entries) {
        const startLine = Math.max(1, e.start_line + 1);
        const endLine = Math.max(startLine, e.end_line + 1);
        let runStart = -1;
        const flushRun = (from: number, to: number) => {
          decos.push({
            range: new monaco.Range(from, 1, to, 1),
            options: {
              glyphMarginClassName: `haru-blame-glyph ${blameAgeClass(e.author_time, nowSec)}`,
              stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
              // Monaco exception: decoration colours are literals by API, not
              // CSS. Fully transparent suppresses the ruler mark for blame.
              overviewRuler: { color: 'rgba(0,0,0,0)', position: monaco.editor.OverviewRulerLane.Right },
            } satisfies monaco.editor.IModelDecorationOptions,
          });
        };
        for (let ln = startLine; ln <= endLine + 1; ln++) {
          const inRange = ln <= endLine;
          const blocked = inRange && bpLines.has(ln);
          if (inRange && !blocked) {
            if (runStart < 0) runStart = ln;
          } else if (runStart >= 0) {
            flushRun(runStart, ln - 1);
            runStart = -1;
          }
        }
      }
      blameDecorationsRef.current?.set(decos);
      updateHudForCursorRef.current(p);
    } catch {
      // Not a repo / git error ? blame stays off for this file.
      clearBlameDecorations();
    }
  };
  const applyBlameRef = useRef(applyBlame);
  applyBlameRef.current = applyBlame;

  const scheduleBlame = (delay = 500) => {
    if (!gitBlameOnRef.current) return;
    if (blameTimerRef.current) clearTimeout(blameTimerRef.current);
    blameTimerRef.current = setTimeout(() => {
      blameTimerRef.current = null;
      void applyBlameRef.current();
    }, delay);
  };
  const scheduleBlameRef = useRef(scheduleBlame);
  scheduleBlameRef.current = scheduleBlame;

  // Toggle / path changes: refetch or tear down. Window focus forces a cheap
  // refresh so commits made elsewhere show up without reopening the tab. Keyed
  // on `path`, so a model swap refetches for the incoming file - the gutter
  // belongs to the attached model, not to the surface.
  useEffect(() => {
    gitBlameOnRef.current = gitBlameOn;
    if (!gitBlameOn) {
      if (blameTimerRef.current) clearTimeout(blameTimerRef.current);
      blameTimerRef.current = null;
      clearBlameDecorations();
      patchEditorTabRef.current(path, { hudEntry: null });
      return;
    }
    scheduleBlame(500);
    const onFocus = () => scheduleBlame(150);
    window.addEventListener('focus', onFocus);
    return () => {
      window.removeEventListener('focus', onFocus);
      if (blameTimerRef.current) {
        clearTimeout(blameTimerRef.current);
        blameTimerRef.current = null;
      }
      clearBlameDecorations();
    };
  }, [gitBlameOn, path]);

  // -- Changed-line decorations: the working tree, from `git diff` ----------
  // The third collection, and the only one whose data comes from OUTSIDE the
  // editor. `gitDiff` (lib/api/git.ts) is already in the app - the Git panel
  // calls it - and it is the whole data source: `gitDiffSource.changedLineMarks`
  // reads the `+`/`-`/`@@` structure straight off that payload. No new command,
  // no new backend surface, and the answer is git's own.
  //
  // "Changed" means changed ON DISK relative to the last commit, so the marks
  // are refreshed when the disk moves - a save, a harness write, a commit made
  // in another window - and not on a keystroke. Refreshing per keystroke would
  // re-answer a question about the previous commit once per character.
  const applyChangedLines = useCallback((p: string, marks: ChangedLineMarks) => {
    changedLinesRef.current = marks;
    // An added line that is also a deletion anchor is a line that was edited,
    // not a gap, so the edit mark wins: one wash per line, never two stacked.
    // The header's counts are the PAINTED ones, not the raw ones - a "+2 -1"
    // readout next to two green lines and no red one is a contradiction the
    // user has to resolve themselves.
    const added = new Set(marks.added);
    const removedOnly = marks.removed.filter((line) => !added.has(line));
    // The count is a HEADER affordance, and the header shows the file the props
    // name, so only a result for that file is written. A late answer for a file
    // the user already left must not repaint a tab they are no longer on.
    setChangedCounts((prev) => {
      const next = { added: marks.addedCount, removed: removedOnly.length };
      if (prev[p]?.added === next.added && prev[p]?.removed === next.removed) return prev;
      return { ...prev, [p]: next };
    });
    const collection = changedDecorationsRef.current;
    const editor = editorRef.current;
    if (!collection || !editor || !isEditorAlive(editor)) return;
    try {
      collection.set([
        ...marks.added.map((line) => changedLineDecoration(line, 'added')),
        ...removedOnly.map((line) => changedLineDecoration(line, 'removed')),
      ]);
    } catch {
      /* the collection died with its editor */
    }
  }, []);

  const clearChangedLines = useCallback((p?: string) => {
    changedLinesRef.current = NO_CHANGED_LINES;
    if (p !== undefined) {
      setChangedCounts((prev) => {
        if (!prev[p]) return prev;
        const next = { ...prev };
        delete next[p];
        return next;
      });
    }
    try {
      changedDecorationsRef.current?.clear();
    } catch {
      /* the collection died with its editor */
    }
  }, []);

  const refreshChangedLines = useCallback(async (p: string) => {
    const dir = sandboxRoot();
    if (!dir || !useEditorSettings.getState().gitUncommittedGutter) {
      clearChangedLines(p);
      return;
    }
    try {
      const payload = await gitDiff(dir, p);
      if (propsPathRef.current !== p) return;
      const editor = editorRef.current;
      const lineCount = editor && isEditorAlive(editor) ? editor.getModel()?.getLineCount() ?? 0 : 0;
      applyChangedLines(p, changedLineMarks(payload, lineCount));
    } catch {
      clearChangedLines(p);
    }
  }, [applyChangedLines, clearChangedLines]);

  useEffect(() => {
    if (!gitUncommittedGutterOn) {
      clearChangedLines(path);
    } else {
      void refreshChangedLines(path);
    }
  }, [gitUncommittedGutterOn, path, clearChangedLines, refreshChangedLines]);

  useEffect(() => {
    if (gitBlameOn) {
      updateHudForCursorRef.current(path);
    }
  }, [gitInlineBlameOn, gitCommitHoverOn, gitBlameOn, path]);

  useEffect(() => {
    const onFileHistory = () => {
      if (!useEditorSettings.getState().gitFileHistory) return;
      const dir = sandboxRoot();
      if (!dir) return;
      setHistoryDrawer({ repoDir: dir, filePath: propsPathRef.current, mode: 'file-history' });
    };
    const onLineHistory = () => {
      if (!useEditorSettings.getState().gitLineHistory) return;
      const dir = sandboxRoot();
      const ed = editorRef.current;
      if (!dir || !ed) return;
      const sel = ed.getSelection();
      const pos = ed.getPosition();
      const start = sel && !sel.isEmpty() ? sel.startLineNumber : (pos?.lineNumber ?? 1);
      const end = sel && !sel.isEmpty() ? sel.endLineNumber : start;
      setHistoryDrawer({
        repoDir: dir,
        filePath: propsPathRef.current,
        mode: 'line-history',
        startLine: start,
        endLine: end,
      });
    };
    const onPrevRev = async () => {
      if (!useEditorSettings.getState().gitPreviousRevisionCompare) return;
      const dir = sandboxRoot();
      const p = propsPathRef.current;
      if (!dir) return;
      try {
        const [, prevText] = await scmPreviousRevision(dir, p);
        const ed = editorRef.current;
        const mod = ed && isEditorAlive(ed) ? ed.getValue() : (liveBuffersRef.current.get(p) ?? contentRef.current);
        setDiffSession({
          path: p,
          original: prevText,
          modified: mod,
          added: 0,
          removed: 0,
          modifiedNote: 'vs previous revision',
        });
      } catch (e) {
        addNotification(e instanceof Error ? e.message : String(e), 'error');
      }
    };
    window.addEventListener('haru:gitlens-file-history', onFileHistory);
    window.addEventListener('haru:gitlens-line-history', onLineHistory);
    window.addEventListener('haru:gitlens-prev-revision', onPrevRev);
    return () => {
      window.removeEventListener('haru:gitlens-file-history', onFileHistory);
      window.removeEventListener('haru:gitlens-line-history', onLineHistory);
      window.removeEventListener('haru:gitlens-prev-revision', onPrevRev);
    };
  }, [addNotification]);

  const scheduleChangedLines = useCallback((p: string, delay = 400) => {
    if (changedTimerRef.current) clearTimeout(changedTimerRef.current);
    changedTimerRef.current = setTimeout(() => {
      changedTimerRef.current = null;
      void refreshChangedLines(p);
    }, delay);
  }, [refreshChangedLines]);

  const scheduleChangedLinesRef = useRef(scheduleChangedLines);
  scheduleChangedLinesRef.current = scheduleChangedLines;
  const clearChangedLinesRef = useRef(clearChangedLines);
  clearChangedLinesRef.current = clearChangedLines;

  // Mount-scoped: the timer, the focus refresh and the harness-write
  // subscription all describe the SURFACE, not the tab, and every one of them
  // re-reads `propsPathRef` so an answer for a file the user has left is
  // dropped rather than painted.
  useEffect(() => {
    scheduleChangedLinesRef.current(propsPathRef.current, 500);
    const onFocus = () => scheduleChangedLinesRef.current(propsPathRef.current, 150);
    window.addEventListener('focus', onFocus);
    // A harness write is the other way the disk moves under an open editor. The
    // payload is the same `{ path }` the conflict prompt already filters on.
    const unsubWrite = globalEventBus.on('agent-stream:file_changed', (payload: unknown) => {
      const written = (payload as { path?: unknown } | null)?.path;
      if (typeof written !== 'string' || !written) return;
      const p = propsPathRef.current;
      if (written.replace(/\\/g, '/') !== p.replace(/\\/g, '/')) return;
      scheduleChangedLinesRef.current(p, 200);
    });
    return () => {
      window.removeEventListener('focus', onFocus);
      unsubWrite();
      if (changedTimerRef.current) {
        clearTimeout(changedTimerRef.current);
        changedTimerRef.current = null;
      }
      clearChangedLinesRef.current();
    };
  }, []);

  // -- Breakpoint decorations: mirror the debug store for THIS path ---------
  // Runs even with no debug session (VS Code shows breakpoints while idle).
  useEffect(() => {
    const applyBps = () => {
      const ed = editorRef.current;
      if (!ed) return;
      const entries = useDebugStore.getState().breakpoints[normPath] ?? [];
      try {
        bpDecorationsRef.current?.set(
          entries.map((e) => ({
            range: new monaco.Range(e.line + 1, 1, e.line + 1, 1),
            options: {
              glyphMarginClassName: e.enabled ? 'haru-bp-glyph' : 'haru-bp-glyph haru-bp-glyph-disabled',
              glyphMarginHoverMessage: { value: e.enabled ? 'Breakpoint' : 'Disabled breakpoint' },
              stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
            } satisfies monaco.editor.IModelDecorationOptions,
          })),
        );
      } catch {
        /* editor already disposing */
      }
    };
    // `handleMount` calls this too, and it has to: this effect runs on the first
    // commit, when `loader.init()` has not resolved and there is no editor yet,
    // so the collection the marks go into does not exist yet either. A mount-only
    // application here would leave a file with breakpoints and no dots until the
    // user happened to toggle one.
    applyBpsRef.current = applyBps;
    applyBps();
    const unsub = useDebugStore.subscribe((s, prev) => {
      if (s.breakpoints[normPath] !== prev.breakpoints[normPath]) {
        applyBps();
        // Blame dots must re-split around the new breakpoint set.
        if (gitBlameOnRef.current) scheduleBlameRef.current(50);
      }
    });
    return () => {
      unsub();
      try {
        bpDecorationsRef.current?.clear();
      } catch {
        /* editor already disposing */
      }
    };
  }, [normPath]);

  // -- Bookmark decorations: mirror the bookmark store for THIS path --------
  useEffect(() => {
    const applyBookmarks = () => {
      const ed = editorRef.current;
      if (!ed) return;
      const lines = bookmarkLinesFor(useBookmarkStore.getState().bookmarks, normPath);
      try {
        bookmarkDecorationsRef.current?.set(
          lines.map((line) => ({
            range: new monaco.Range(line, 1, line, 1),
            options: {
              // Line decorations, not glyph margin: the glyph margin's click
              // handler belongs to breakpoints, and a bookmark dot must not
              // silently create one.
              linesDecorationsClassName: 'haru-bookmark-glyph',
              hoverMessage: { value: 'Bookmark' },
              stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges,
            } satisfies monaco.editor.IModelDecorationOptions,
          })),
        );
      } catch {
        /* editor already disposing */
      }
    };
    applyBookmarksRef.current = applyBookmarks;
    applyBookmarks();
    const unsub = useBookmarkStore.subscribe((s, prev) => {
      if (s.bookmarks[normPath] !== prev.bookmarks[normPath]) applyBookmarks();
    });
    return () => {
      unsub();
      try {
        bookmarkDecorationsRef.current?.clear();
      } catch {
        /* editor already disposing */
      }
    };
  }, [normPath]);

  // -- Inline AI actions: capture the live selection, then let the overlay
  //    request a one-off answer. The buffer is never mutated until Apply.
  useEffect(() => {
    const handler = (event: Event) => {
      const detail = (event as CustomEvent<{ kind?: EditorAiKind; prompt?: string }>).detail || {};
      const kind = detail.kind;
      if (!kind) return;
      if (paneId && useStore.getState().focusedPaneId !== paneId) return;
      const ed = editorRef.current;
      const model = ed?.getModel();
      if (!ed || !model) return;

      const selection = ed.getSelection();
      const position = ed.getPosition() ?? { lineNumber: 1, column: 1 };
      const lastLine = model.getLineCount();
      const lastColumn = model.getLineMaxColumn(lastLine);
      let range: monaco.Range;
      let code: string;

      if (kind === 'completion') {
        const before = model.getValueInRange(new monaco.Range(1, 1, position.lineNumber, position.column));
        const after = model.getValueInRange(new monaco.Range(position.lineNumber, position.column, lastLine, lastColumn));
        range = new monaco.Range(position.lineNumber, position.column, position.lineNumber, position.column);
        code = `${before}\n// <cursor>\n${after}`;
      } else if (selection && !selection.isEmpty()) {
        range = selection;
        code = model.getValueInRange(selection);
      } else {
        range = new monaco.Range(1, 1, lastLine, lastColumn);
        code = model.getValue();
      }

      setAiResult(null);
      setAiError(null);
      setAiModel(null);
      setAiRequest({
        kind,
        path: propsPathRef.current,
        language: languageId,
        code,
        range,
        prompt: detail.prompt,
      });
    };
    window.addEventListener('haru:ai-action', handler);
    return () => window.removeEventListener('haru:ai-action', handler);
  }, [languageId, paneId]);

  const runAi = useCallback(async (prompt: string) => {
    if (!aiRequest) return;
    const profile = useStore.getState().profile;
    setAiLoading(true);
    setAiError(null);
    setAiResult(null);
    try {
      const next = await aiEditRun({
        kind: aiRequest.kind,
        prompt: prompt || 'Apply the requested change.',
        code: aiRequest.code,
        language: aiRequest.language,
        path: aiRequest.path,
        provider: profile?.aiEditApiProvider,
        model: profile?.aiModel,
      });
      setAiResult(next.text);
      setAiModel(next.model);
    } catch (e) {
      setAiError(e instanceof Error ? e.message : String(e));
    } finally {
      setAiLoading(false);
    }
  }, [aiRequest]);

  const applyAi = useCallback((mode: 'replace' | 'insert') => {
    const ed = editorRef.current;
    if (!ed || !aiRequest || !aiResult) return;
    if (mode === 'replace') {
      ed.executeEdits('haru-ai-edit', [{
        range: aiRequest.range,
        text: aiResult,
        forceMoveMarkers: true,
      }]);
    } else {
      const end = aiRequest.range.getEndPosition();
      const text = aiRequest.kind === 'completion'
        ? aiResult
        : `\n${aiResult}`;
      ed.executeEdits('haru-ai-edit', [{
        range: new monaco.Range(end.lineNumber, end.column, end.lineNumber, end.column),
        text,
        forceMoveMarkers: true,
      }]);
    }
    setAiRequest(null);
    setAiResult(null);
    setAiModel(null);
    ed.focus();
  }, [aiRequest, aiResult]);

  useEffect(() => {
    // The two timer maps are mutated but never replaced, so the objects this
    // effect captured are the same ones the cleanup will find - `handleChange`
    // and the HUD update add entries to them long after this effect ran, which
    // is precisely why the flush below reads them instead of a snapshot taken
    // here.
    const didChangeTimers = didChangeTimersRef.current;
    const hudTypingTimers = hudTypingTimersRef.current;
    return () => {
      // Unregister the editor instance from agent decorations - for whichever
      // file is still BOUND. A swap re-registers under the incoming path, so
      // this must read the ref, not the first render's `path`.
      unregisterBoundEditor();
      // Drop the context-menu subscriptions
      for (const d of menuDisposablesRef.current) {
        try {
          d.dispose();
        } catch {
          /* editor already disposing */
        }
      }
      menuDisposablesRef.current = [];
      // Close any open menu so it cannot outlive the editor
      setEditorMenu(null);
      // Disconnect ResizeObserver
      roRef.current?.disconnect();
      roRef.current = null;
      layoutUnsubRef.current?.();
      layoutUnsubRef.current = null;
      // Clear cursor position in status bar. Through the ref, like every other
      // consumer in this file: the prop is a fresh closure per parent render and
      // it may not become a dependency, because a new identity would run this
      // whole teardown - unregistering the editor and flushing the buffer - on
      // every render of the parent.
      onCursorChangeRef.current?.(null);
      // Flush pending didChange for every path this surface ever reported
      for (const [p, timer] of [...didChangeTimers]) {
        clearTimeout(timer);
        didChangeTimers.delete(p);
        sendDidChangeRef.current(p);
      }
      for (const timer of hudTypingTimers.values()) clearTimeout(timer);
      hudTypingTimers.clear();
      if (blameTimerRef.current) {
        clearTimeout(blameTimerRef.current);
        blameTimerRef.current = null;
      }
      if (hudScrollRafRef.current !== null) {
        cancelAnimationFrame(hudScrollRafRef.current);
        hudScrollRafRef.current = null;
      }
      if (settleRafRef.current !== null) {
        cancelAnimationFrame(settleRafRef.current);
        settleRafRef.current = null;
      }
      if (revealRafRef.current) {
        for (const id of revealRafRef.current) cancelAnimationFrame(id);
        revealRafRef.current = null;
      }
      if (swapRafRef.current !== null) {
        cancelAnimationFrame(swapRafRef.current);
        swapRafRef.current = null;
      }
      try {
        blameDecorationsRef.current?.clear();
        inlineBlameDecorationsRef.current?.clear();
      } catch {
        /* editor already disposing */
      }
      blameDecorationsRef.current = null;
      inlineBlameDecorationsRef.current = null;
      blameEntriesRef.current = [];
      try {
        bpDecorationsRef.current?.clear();
      } catch {
        /* editor already disposing */
      }
      bpDecorationsRef.current = null;
      try {
        changedDecorationsRef.current?.clear();
      } catch {
        /* editor already disposing */
      }
      changedDecorationsRef.current = null;
      changedLinesRef.current = NO_CHANGED_LINES;
      try {
        selectionDecorationsRef.current?.clear();
      } catch {
        /* editor already disposing */
      }
      selectionDecorationsRef.current = null;
    };
  }, [unregisterBoundEditor]);

  // -- View state: save for one file, restore for another -------------------
  // Two stores, one save. `saveViewState` on the <Editor> prop gives
  // @monaco-editor/react an in-memory cache it saves on `path` change and
  // restores right after setModel, which is what carries cursor + selection +
  // scroll across a swap inside one session. The localStorage record is what
  // carries them across a restart, and it is also this surface's own
  // bookkeeping, so it is written on the same debounce and to the same store
  // record. Restoring into the localStorage copy is best-effort and always
  // loses to the library's fresher in-memory restore, which runs immediately
  // after setModel returns.
  const saveViewStateNow = useCallback((p: string, ed: monaco.editor.ICodeEditor | null) => {
    const timer = viewStateTimersRef.current.get(p);
    if (timer) { clearTimeout(timer); viewStateTimersRef.current.delete(p); }
    if (!ed) return;
    try {
      const state = ed.saveViewState();
      persistViewStateForPath(p, state);
      patchEditorTabRef.current(p, { view: viewRecordFor(ed) });
    } catch {
      /* view state not available */
    }
  }, []);

  const scheduleViewStatePersist = useCallback((p: string, ed: monaco.editor.ICodeEditor) => {
    const timer = viewStateTimersRef.current.get(p);
    if (timer) clearTimeout(timer);
    viewStateTimersRef.current.set(p, setTimeout(() => {
      viewStateTimersRef.current.delete(p);
      saveViewStateNow(p, ed);
    }, 1000));
  }, [saveViewStateNow]);

  const saveViewStateNowRef = useRef(saveViewStateNow);
  saveViewStateNowRef.current = saveViewStateNow;
  const scheduleViewStatePersistRef = useRef(scheduleViewStatePersist);
  scheduleViewStatePersistRef.current = scheduleViewStatePersist;

  // Restored-tab backfill. The model this editor is about to be bound to is
  // only created if none exists for the URI, and a tab restored from storage
  // can be bound to an already-empty one; hydrateFromContent fills either case
  // and the retrying effect covers a model created after this point.
  // Seed the record for a file this surface has never seen: a buffer restored
  // by hot exit is already unsaved, so the save affordance has to be lit before
  // the first keystroke, and the view state has to exist before the user has
  // scrolled it anywhere.
  useEffect(() => {
    const existing = useEditorTabStore.getState().editorTabs[path];
    if (existing) return;
    useEditorTabStore.getState().patchEditorTab(path, {
      dirty: useStore.getState().dirtyFiles.includes(path),
      view: viewRecordFor(editorRef.current),
    });
  }, [path]);

  // -- Rebind on a model swap -----------------------------------------------
  // Everything registered against a FILE moves here. It runs after the child's
  // setModel (both are passive effects, children first), so the model is
  // already the incoming one.
  useEffect(() => {
    const editor = editorRef.current;
    if (!editor) return;
    const outgoing = boundPathRef.current;
    boundPathRef.current = path;

    if (outgoing !== path) {
      unregisterEditor(outgoing, editor);
      // The conflict registry is keyed by path for the same reason: leaving a
      // disposed-pane instance registered under the file we just left would
      // decorate the wrong file and crash on the next delta.
      unregisterConflictEditor(outgoing, editor);
    }
    registerBoundEditor(path, editor);
    pendingFlushCallbacks.set(path, () => sendDidChangeRef.current(path));

    // Agent lock badge. A model swap must re-arm it, or a file the harness
    // locked while it was off screen comes back editable.
    const unsubLock = globalEventBus.on('haru:agent-lock-changed', (ev: unknown) => {
      const e = ev as { path?: string; locked?: boolean; runId?: string };
      if (e.path !== path) return;
      patchEditorTabRef.current(path, { agentRunId: e.locked ? (e.runId ?? '') : null });
    });

    // Jump-to-location requests from the Problems panel (and future callers,
    // e.g. search results). Dispatched as a window CustomEvent because the
    // caller opens the file tab first (async) then fires this - so the event
    // can land while this file is off screen. It is filtered by path here and
    // re-armed on every swap, and a swap that happened after the event is
    // harmless: `setModel` resets the caret, and the surface restores the
    // file's saved view state immediately after.
    const handleGotoLine = (ev: Event) => {
      const detail = (ev as CustomEvent).detail as { path?: string; line?: number; column?: number } | undefined;
      if (!detail || detail.path !== path || !detail.line) return;
      if (!isEditorAlive(editor)) return;
      editor.revealLineInCenter(detail.line);
      editor.setPosition({ lineNumber: detail.line, column: detail.column ?? 1 });
      editor.focus();
    };
    window.addEventListener('haru:goto-line', handleGotoLine);

    return () => {
      window.removeEventListener('haru:goto-line', handleGotoLine);
      unsubLock();
      if (editorRef.current && registeredPathRef.current === path) {
        unregisterEditor(path, editorRef.current);
        unregisterConflictEditor(path, editorRef.current);
        registeredPathRef.current = null;
      }
      pendingFlushCallbacks.delete(path);
    };
  }, [path, registerBoundEditor]);

  // Harness writes can land on a file that is NOT the one on screen - the
  // conflict is parked against the path, not against a mounted editor, and
  // EditorConflictPrompt only ever renders for the bound file. Recording it for
  // every path is what lets the prompt be waiting the moment the user switches
  // to that tab. Mount-scoped: a swap must not drop a parked conflict.
  useEffect(() => {
    const unsub = globalEventBus.on('haru:editor-conflict', (payload: unknown) => {
      const p = (payload as { path?: string } | null)?.path;
      if (typeof p !== 'string') return;
      patchEditorTabRef.current(p, { conflict: true });
    });
    return unsub;
  }, []);

  // -- Model swap -----------------------------------------------------------
  // The one event that means "a different file is on screen now". It fires
  // inside the child's setModel, i.e. BEFORE this component's rebind effect, so
  // the incoming file is read from `propsPathRef` (written during render) and
  // the outgoing one from `boundPathRef` (written by the rebind effect).
  //
  // Registered from `handleMount`, NOT from a mount effect on this component.
  // That is not a style choice: @monaco-editor/react calls `onMount` from the
  // `.then()` of `loader.init()`, so the editor does not exist during the first
  // commit's effects - an effect here would read a null `editorRef` and quietly
  // never subscribe, taking the swap's view-state save, HUD reset, re-measure
  // and blame refresh with it. `handleMount` is the only place the editor is
  // guaranteed to exist.
  const registerSwapHandler = (editor: monaco.editor.ICodeEditor): monaco.IDisposable | null => {
    // The optional `?.` keeps a test double or a half-torn-down editor from
    // turning a metrics nudge into a broken mount.
    return editor.onDidChangeModel?.(() => {
      if (!isEditorAlive(editor)) return;
      const incoming = propsPathRef.current;
      const outgoing = boundPathRef.current;
      if (incoming === outgoing) return;
      reportEditorMetrics(editor, 'swap:before', incoming);

      // The outgoing file's debounced view state is due before it goes: its
      // cursor, selection and scroll are about to be replaced by the
      // incoming's, and after setModel the editor can no longer report them.
      if (outgoing) saveViewStateNowRef.current(outgoing, editor);
      flushHotExitRef.current(outgoing);

      // Stale per-file chrome: the incoming file's HUD coordinates were taken
      // in a different viewport, and its typing-suppression must not leak.
      patchEditorTabRef.current(incoming, { hudTyping: false, hudGutterHover: false });
      const hTimer = hudTypingTimersRef.current.get(incoming);
      if (hTimer) { clearTimeout(hTimer); hudTypingTimersRef.current.delete(incoming); }
      setLineCount(editor.getModel()?.getLineCount() ?? 0);
      updateCrumbsRef.current(incoming);
      const pos = editor.getPosition();
      onCursorChangeRef.current?.(pos ? { line: pos.lineNumber, column: pos.column } : null);

      // The new file's own saved view state. This lands inside setModel, so the
      // library's in-memory restore - which is newer whenever this file has
      // been on screen already - overwrites it a moment later.
      try {
        const saved = restoreViewStateForPath(incoming);
        if (saved) editor.restoreViewState(saved);
      } catch {
        /* malformed view state - start fresh */
      }
      // The restored selection belongs to the incoming file; repaint its
      // covered lines now (the library's own restore right after re-fires the
      // cursor-selection event, which syncs again). The signature resets too:
      // identical spans in the new file are not already painted there.
      selectionPaintSignatureRef.current = null;
      syncSelectedLineDecorationsRef.current();
      if (gitBlameOnRef.current) scheduleBlameRef.current(400);
      // The marks belong to the ATTACHED model, so they are re-derived for the
      // incoming file rather than carried over from the outgoing one.
      scheduleChangedLinesRef.current(incoming, 400);

      // A swap is not a resize, and it is the moment a file's view lines are
      // built from scratch. The host is NOT hidden here - that is the whole
      // point of the swap - so re-measuring is safe and cheap, and it is the
      // only thing that can put back a fontInfo cached before the face
      // applied. Deferred one frame so the DOM has the new model's rows.
      const raf = requestAnimationFrame(() => {
        if (!isEditorAlive(editor)) return;
        try { editor.layout(); } catch { /* editor disposing */ }
        remeasureEditorFonts(editor);
        patchEditorTabRef.current(incoming, {});
        reportEditorMetrics(editor, 'swap:after', incoming);
      });
      swapRafRef.current = raf;
    }) ?? null;
  };
  const registerSwapHandlerRef = useRef(registerSwapHandler);
  registerSwapHandlerRef.current = registerSwapHandler;

  // -- References: the list, and the peek -----------------------------------
  const runFindUsages = useCallback(async () => {
    const editor = editorRef.current;
    if (!editor || !isEditorAlive(editor)) return;
    const model = editor.getModel();
    const pos = editor.getPosition();
    if (!model || !pos) return;
    const p = propsPathRef.current;
    // Optimistic: the panel opens immediately with the symbol it is about, and
    // ProgressDots in place of the rows until the server answers. A language
    // server round trip is tens of milliseconds and the wait is the whole
    // reason a "nothing happened" feeling exists here.
    setUsages({ path: p, symbol: symbolAt(model, pos.lineNumber, pos.column), groups: [], ok: null });
    const result = await collectReferences({ path: p, line: pos.lineNumber, column: pos.column }, model);
    // The user may have moved on, or the surface may have been swapped under us.
    if (propsPathRef.current !== p) return;
    setUsages({ path: p, ...result });
  }, []);
  const runFindUsagesRef = useRef(runFindUsages);
  runFindUsagesRef.current = runFindUsages;

  const closeUsages = useCallback(() => setUsages(null), []);

  /**
   * Peek every reference. The locations are fetched here rather than handed to
   * `editor.action.peekLocations` blind, because the command takes them as
   * arguments and would otherwise have no way to say "none" — a peek widget
   * that opens empty looks like a broken keybinding.
   */
  const peekReferences = useCallback(async (editor: monaco.editor.ICodeEditor) => {
    if (!editor || !isEditorAlive(editor)) return;
    const model = editor.getModel();
    const pos = editor.getPosition();
    if (!model || !pos) return;
    const p = propsPathRef.current;
    const { groups } = await collectReferences({ path: p, line: pos.lineNumber, column: pos.column }, model);
    // Both guards: the file must still be the one on screen, and the editor must
    // not have been swapped out from under the await (the diff view does exactly
    // that).
    if (propsPathRef.current !== p || !isEditorAlive(editor)) return;
    const locations = groups.flatMap((group) =>
      group.hits.map((hit) => ({
        uri: monaco.Uri.parse(pathToUri(group.path)),
        range: new monaco.Range(hit.line, hit.column, hit.line, hit.column),
      })),
    );
    if (locations.length === 0) {
      addNotification(`No references found${symbolAt(model, pos.lineNumber, pos.column) ? '' : ' at the caret'}`, 'info');
      return;
    }
    // `IEditorAction.run` is typed as taking no arguments, but the peek command's
    // registered handler takes four (goToCommands.js:652). The cast is the
    // documented seam, not a guess: those are the exact arity and types the
    // `CommandsRegistry` metadata declares for `editor.action.peekLocations`.
    const peek = editor.getAction('editor.action.peekLocations') as
      | { run: (uri: monaco.Uri, position: monaco.Position, locations: unknown[], multiple: string) => Promise<void> }
      | undefined;
    await peek?.run(model.uri, pos, locations, 'peek');
  }, [addNotification]);
  const peekReferencesRef = useRef(peekReferences);
  peekReferencesRef.current = peekReferences;

  // -- Diff mode ------------------------------------------------------------
  /**
   * Open the diff, if there is one to open.
   *
   * The HEAD text is RECOVERED by reverse-applying `git diff` to the text we
   * already hold (`gitDiffSource.headTextFromDiff`) - the app has no
   * "show me a file at a ref" command, and inventing one is not this file's
   * call. The recovery verifies every hunk against the text it is patching, so a
   * stale patch fails loudly instead of producing a confident wrong file.
   *
   * A buffer with unsaved edits cannot be patched at all - git never saw those
   * lines - so the diff falls back to the file on disk and says so in its
   * header. Offering "the committed version" is still the useful answer; showing
   * it as if it were the buffer would not be.
   *
   * The editor is NOT torn down until the diff is known to be real: the fetch
   * is async, and a user who asked for a diff on a clean file has no reason to
   * watch their buffer blink out and back.
   */
  const openDiff = useCallback(async (p: string) => {
    const editor = editorRef.current;
    const buffer = editor && isEditorAlive(editor)
      ? editor.getValue()
      : (liveBuffersRef.current.get(p) ?? contentRef.current);
    const dir = sandboxRoot();
    if (!dir) {
      addNotification('Open a project to compare this file with the last commit.', 'info');
      return;
    }
    setDiffBusy(true);
    try {
      const payload = await gitDiff(dir, p);
      if (propsPathRef.current !== p) return;   // the user changed tabs mid-fetch
      if (gitDiffUnavailable(payload)) {
        addNotification('Git could not open a repository for this file.', 'error');
        return;
      }
      let head = headTextFromDiff(buffer, payload);
      let modified = buffer;
      let modifiedNote: string | null = null;
      if (!head.ok) {
        const onDisk = await readFile(p).catch(() => null);
        if (typeof onDisk !== 'string') {
          addNotification(diffFailureSentence(head.reason), 'error');
          return;
        }
        head = headTextFromDiff(onDisk, payload);
        if (!head.ok) {
          addNotification(diffFailureSentence(head.reason), 'error');
          return;
        }
        modified = onDisk;
        modifiedNote = 'unsaved changes not shown';
      }
      const marks = changedLineMarks(payload, modified.split('\n').length);
      // The file editor is about to unmount, which disposes this editor
      // instance. Hand it back to the agent-decorations registry FIRST: that
      // registry outlives the surface and calls into every instance it holds
      // when a lock is released.
      unregisterBoundEditor();
      if (changedTimerRef.current) {
        clearTimeout(changedTimerRef.current);
        changedTimerRef.current = null;
      }
      if (swapRafRef.current !== null) {
        cancelAnimationFrame(swapRafRef.current);
        swapRafRef.current = null;
      }
      if (settleRafRef.current !== null) {
        cancelAnimationFrame(settleRafRef.current);
        settleRafRef.current = null;
      }
      if (revealRafRef.current) {
        for (const id of revealRafRef.current) cancelAnimationFrame(id);
        revealRafRef.current = null;
      }
      setEditorMenu(null);
      setUsages(null);
      setDiffSession({ path: p, original: head.original, modified, added: marks.addedCount, removed: marks.removedCount, modifiedNote });
    } catch {
      addNotification('Could not read the diff for this file.', 'error');
    } finally {
      setDiffBusy(false);
    }
  }, [addNotification, unregisterBoundEditor]);

  const toggleDiff = useCallback(async () => {
    if (inDiffModeRef.current) {
      setDiffSession(null);
      return;
    }
    await openDiff(propsPathRef.current);
  }, [openDiff]);
  const toggleDiffRef = useRef(toggleDiff);
  toggleDiffRef.current = toggleDiff;

  const usagesOpenRef = useRef(usagesOpen);
  usagesOpenRef.current = usagesOpen;
  const inDiffModeRef = useRef(inDiffMode);
  inDiffModeRef.current = inDiffMode;
  const diffSessionRef = useRef(diffSession);
  diffSessionRef.current = diffSession;

  // Returning from the diff re-mounts the file editor; `handleMount`
  // re-registers the new instance, re-creates the decoration collections and
  // re-applies both the breakpoints and the changed-line marks. Nothing has to
  // be restored by hand - the models came out of the registry untouched,
  // because the file <Editor> is mounted with `keepCurrentModel`.
  useEffect(() => {
    if (!inDiffMode) return;
    // Belt and braces for the unregister in `openDiff`: if the diff was opened
    // by any other route, this still hands the disposed instance back before
    // anything can call into it.
    unregisterBoundEditor();
  }, [inDiffMode, unregisterBoundEditor]);

  const handleMount: OnMount = (editor) => {
    editorRef.current = editor;
    setLineCount(editor.getModel()?.getLineCount() ?? 0);

    // Vim mode is a layer on top of Monaco, not a Monaco option. It is
    // dynamically imported so the parser and the ~100 key handlers only enter
    // the bundle for users who actually turn it on, and it is disposed with
    // the editor instead of surviving a tab swap.
    const applyVim = (on: boolean) => {
      if (on && !vimRef.current) {
        void import('monaco-vim')
          .then(({ initVimMode }) => {
            if (!isEditorAlive(editor) || !useEditorSettings.getState().vimMode) return;
            vimRef.current = initVimMode(editor, vimStatusRef.current);
          })
          .catch((err: unknown) => {
            // A missing Vim adapter must not take the editor down. The setting
            // stays on; the next mount retries.
            console.error('[editor] vim mode failed to load', err);
          });
      } else if (!on && vimRef.current) {
        vimRef.current.dispose();
        vimRef.current = null;
      }
    };
    applyVim(useEditorSettings.getState().vimMode);
    const unsubVim = useEditorSettings.subscribe((s) => applyVim(s.vimMode));
    // Test doubles and a half-torn-down editor do not implement onDidDispose;
    // missing cleanup there must not break the mount.
    if (typeof editor.onDidDispose === 'function') {
      editor.onDidDispose(() => {
        unsubVim();
        vimRef.current?.dispose();
        vimRef.current = null;
      });
    }
    // One decorations collection per editor instance (cleared/refilled by
    // applyBlame; disposed with the editor on unmount). Three, and they are
    // kept apart on purpose: blame refreshes on a 500ms debounce, breakpoints
    // on a store write, and the changed-line marks on a git call - a shared
    // collection would let the fastest one erase the other two.
    blameDecorationsRef.current = editor.createDecorationsCollection();
    bpDecorationsRef.current = editor.createDecorationsCollection();
    changedDecorationsRef.current = editor.createDecorationsCollection();
    diagnosticsDecorationsRef.current = editor.createDecorationsCollection();
    // Appended last so the three long-standing collections keep their mount
    // order (tests and the diagnostics lane rely on it).
    bookmarkDecorationsRef.current = editor.createDecorationsCollection();
    inlineBlameDecorationsRef.current = editor.createDecorationsCollection();
    // Appended last for the same mount-order reason as the bookmark one.
    selectionDecorationsRef.current = editor.createDecorationsCollection();
    selectionPaintSignatureRef.current = null;
    setEditorEpoch((n) => n + 1);

    // The agent-decorations registry, on mount and not only on a path change.
    // A lock applied while this pane was showing a different file has to reach
    // this instance, and a lock released while the diff was open must not be
    // applied to a disposed one - see `unregisterBoundEditor`.
    registerBoundEditor(propsPathRef.current, editor);
    // Both of these are per-editor state the mount-time effects above could not
    // paint, because at that point there was no editor to paint them on.
    applyBpsRef.current();
    applyBookmarksRef.current();
    if (changedLinesRef.current.hunkCount > 0) applyChangedLines(propsPathRef.current, changedLinesRef.current);

    // Gutter click ? toggle breakpoint (0-based line in the debug store).
    // Runs regardless of blame/debug session state; the store pushes to a
    // live DAP adapter itself when one exists.
    // -- Whole-line selection: gutter click, triple-click, Ctrl+L / Alt+L --
    // Monaco core already dispatches a line-number press and a triple-click to
    // its LineSelect command, and this listener runs AFTER that dispatch, so
    // applying the same whole-line range here is an idempotent guarantee, not
    // a second behaviour — it keeps the gesture first-class on this surface
    // even if a core default (selectOnLineNumbers) drifts. Shift/Alt/Meta are
    // skipped: core owns shift-extended line drags and Alt multi-cursor, and
    // wherever this layer stands aside the core result stands.
    const applySelectionRanges = (ranges: SelectionRangeLike[]) => {
      if (ranges.length === 0) return;
      if (ranges.length > 1 && typeof editor.setSelections === 'function') {
        editor.setSelections(
          ranges.map((r) => ({
            startLineNumber: r.startLineNumber,
            startColumn: r.startColumn,
            endLineNumber: r.endLineNumber,
            endColumn: r.endColumn,
            selectionStartLineNumber: r.startLineNumber,
            selectionStartColumn: r.startColumn,
            positionLineNumber: r.endLineNumber,
            positionColumn: r.endColumn,
          })),
        );
        return;
      }
      const r = ranges[0];
      editor.setSelection(new monaco.Range(r.startLineNumber, r.startColumn, r.endLineNumber, r.endColumn));
    };
    const selectWholeLine = (lineNumber: number) => {
      if (!isEditorAlive(editor)) return;
      const model = editor.getModel();
      if (!model || model.isDisposed()) return;
      applySelectionRanges([wholeLineRange(model, lineNumber)]);
    };
    const expandSelection = () => {
      if (!isEditorAlive(editor)) return;
      const model = editor.getModel();
      if (!model || model.isDisposed()) return;
      applySelectionRanges(
        expandSelectionRanges(model, editor.getSelections?.() ?? [], editor.getPosition()),
      );
    };

    editor.onMouseDown((e) => {
      const pos = e.target.position;
      if (!pos) return;
      if (e.target.type === monaco.editor.MouseTargetType.GUTTER_GLYPH_MARGIN) {
        useDebugStore.getState().toggleBreakpoint(propsPathRef.current, pos.lineNumber - 1);
        return;
      }
      if (e.event.altKey || e.event.shiftKey || e.event.metaKey) return;
      const onLineNumber = e.target.type === monaco.editor.MouseTargetType.GUTTER_LINE_NUMBERS;
      const tripleClick =
        e.event.detail >= 3 &&
        (e.target.type === monaco.editor.MouseTargetType.CONTENT_TEXT ||
          e.target.type === monaco.editor.MouseTargetType.CONTENT_EMPTY);
      if (onLineNumber || tripleClick) selectWholeLine(pos.lineNumber);
    });

    // Always re-apply on mount. A pane can be created while the stylesheet is
    // still settling, and an occluded window never gets a rAF, so relying on
    // the deferred pass left new editors on the static base theme.
    try {
      applyHaruTheme();
    } catch {
      monaco.editor.setTheme(activeHaruThemeName());
    }

    // Restored-tab view state for the file bound at mount. A swap is handled by
    // `onDidChangeModel` above, so this only has to cover the first bind.
    try {
      const savedState = restoreViewStateForPath(propsPathRef.current);
      if (savedState) editor.restoreViewState(savedState);
    } catch {
      /* malformed view state - start fresh */
    }

    // Let Monaco measure its own container. Passing an explicit dimension makes
    // layout() use it verbatim, which fights automaticLayout: when the value is
    // stale the line-number and content layers end up on different scroll
    // offsets (gutters showing line N beside line N-11) and the text clips at
    // the left edge. A no-arg layout() re-measures from the live DOM instead.
    const layoutToHost = () => {
      const host = editorHostRef.current;
      if (!host || !isEditorAlive(editor)) return;
      if (host.clientWidth > 0 && host.clientHeight > 0) editor.layout();
    };

    // A pane revealed from `display: none` needs more than a relayout.
    //
    // A 0x0 host means monaco laid the editor out as an empty viewport, and
    // monaco never revisits that on its own: `automaticLayout` listens for
    // WINDOW resizes, and flipping an ancestor's `display` is not one. So the
    // reveal is the only chance to get the viewport back, and it has to do the
    // two things a click does - because a click is what was observed to fix
    // this, and a click runs `remeasureEditorFonts`, not just `layout()`. A bare
    // `layoutToHost()` re-reads the box but leaves monaco's cached fontInfo —
    // the single `fontInfo` that drives every view line's vertical offset and
    // every glyph's advance - exactly as the 0x0 mount left it.
    //
    // The layout is deferred a double frame on purpose. The ResizeObserver
    // callback can land before the `display: flex` flip has been committed to
    // the WebView's layout tree, so an immediate `layout()` reads a box that
    // is not the final one - which is the same stale measurement, one frame
    // later. Both frames are recorded so unmount can cancel them.
    const recoverFromReveal = () => {
      if (!isEditorAlive(editor)) return;
      const p = propsPathRef.current;
      reportEditorMetrics(editor, 'reveal:before', p);
      const first = requestAnimationFrame(() => {
        const second = requestAnimationFrame(() => {
          revealRafRef.current = null;
          if (!isEditorAlive(editor)) return;
          layoutToHost();
          remeasureEditorFonts(editor);
          patchEditorTabRef.current(propsPathRef.current, {});
          reportEditorMetrics(editor, 'reveal:after', propsPathRef.current);
        });
        revealRafRef.current = [second];
      });
      revealRafRef.current = [first];
    };

    const observeTarget = editorHostRef.current;
    if (observeTarget) {
      let lastW = 0;
      let lastH = 0;
      const ro = new ResizeObserver((entries) => {
        const rect = entries[0]?.contentRect;
        const w = rect?.width ?? 0;
        const h = rect?.height ?? 0;
        // A whole pane can still be display:none (a collapsed dock card, a
        // hidden split below the fold), so a 0 -> non-zero jump still means
        // "this editor has just become visible": every viewport-relative
        // coordinate cached from before the hide (blame HUD above all) is
        // stale, and monaco laid the editor out as an empty viewport while it
        // was gone. A tab switch is NOT such a jump - it does not change the
        // host's box, and the model-swap handler covers that case instead.
        const revealed = (lastW === 0 || lastH === 0) && w > 0 && h > 0;
        lastW = w;
        lastH = h;
        // isEditorAlive first: this callback keeps firing after the pane that
        // owns the editor is gone, and a dead editor must not be laid out.
        if (!isEditorAlive(editor)) return;
        queueMicrotask(() => {
          if (revealed) recoverFromReveal();
          else layoutToHost();
        });
      });
      ro.observe(observeTarget);
      roRef.current = ro;
    }

    // Also subscribe to layout-affecting Zustand slices so that terminal /
    // sidebar / right-panel toggles (which are CSS transitions, not DOM size
    // events) also trigger a relayout after the animation settles.
    const unsubLayout = useStore.subscribe((s, prev) => {
      if (
        s.terminalVisible !== prev.terminalVisible ||
        s.rightPanelOpen !== prev.rightPanelOpen ||
        s.leftSidebarCollapsed !== prev.leftSidebarCollapsed
      ) {
        // Wait for the panel expand/collapse animation (~200 ms) before laying out
        setTimeout(() => {
          layoutToHost();
        }, 220);
      }
    });
    layoutUnsubRef.current = unsubLayout;

    editor.onDidChangeModelContent(() => {
      const p = propsPathRef.current;
      // Latches for THIS file, so a model swap back to it can never re-seed
      // the buffer from a stale `content` and lose the edits.
      userOwnedPathsRef.current.add(p);
      // THE keystroke blink lived here. useStore is wrapped in zustand's persist
      // with no debounce, so *every* set() runs partialize (which sorts and walks
      // all tabs) and then JSON.stringify + a synchronous localStorage.setItem of
      // the whole hot-exit state - including every dirty tab's full text, capped
      // at 4 MB. Doing that inside monaco's own change event, on every keystroke,
      // blocked the main thread before the typed character could be painted, and
      // every subscriber re-ran. The dirty flag is a clean -> dirty edge, not a
      // level, so write it once and let this handler stay idempotent.
      markTabDirty(p);
      // setLineCount passes the same number for every non-newline keystroke, which
      // React bails out of, so only a real line change costs a render.
      setLineCount(editor.getModel()?.getLineCount() ?? 0);
      scheduleViewStatePersistRef.current(p, editor);
      hideHudWhileTypingRef.current(p);
      scheduleBlameRef.current(500); // debounce blame refresh after edits
      scheduleHotExitRef.current(p); // hot exit: buffer -> store, off the caret path
      // An edit can change which lines the selection covers without a cursor
      // move (line lengths move under it). Deferred out of the change
      // dispatch so the decoration set never re-enters a model change.
      queueMicrotask(() => syncSelectedLineDecorationsRef.current());
    });
    editor.onDidChangeCursorPosition(() => {
      const p = propsPathRef.current;
      scheduleViewStatePersistRef.current(p, editor);
      const pos = editor.getPosition();
      cursorLinesRef.current.set(p, pos ? pos.lineNumber : 1);
      updateCrumbsRef.current(p);
      updateHudForCursorRef.current(p);
      onCursorChangeRef.current?.(pos ? { line: pos.lineNumber, column: pos.column } : null);
    });
    // Every path that changes the selection — gutter click, triple-click,
    // Ctrl+L, shift-drag, programmatic set — lands here, which is what makes
    // the whole-line paint follow all of them without per-gesture wiring.
    // Optional-chained: test doubles and half-torn-down editors may not
    // implement it, and a missing repaint must never break a mount.
    editor.onDidChangeCursorSelection?.(() => {
      syncSelectedLineDecorationsRef.current();
    });
    editor.onDidScrollChange(() => {
      const p = propsPathRef.current;
      scheduleViewStatePersistRef.current(p, editor);
      // Keep the blame HUD glued to the cursor line while scrolling.
      if (hudScrollRafRef.current !== null) return;
      hudScrollRafRef.current = requestAnimationFrame(() => {
        hudScrollRafRef.current = null;
        patchEditorTabRef.current(propsPathRef.current, {});
      });
    });
    // Hide the HUD whenever the pointer is over the gutter (dots carry their
    // own hover cards); restore once it returns to the text area.
    editor.onMouseMove((e) => {
      const t = e.target.type;
      const overGutter =
        t === monaco.editor.MouseTargetType.GUTTER_GLYPH_MARGIN ||
        t === monaco.editor.MouseTargetType.GUTTER_LINE_NUMBERS ||
        t === monaco.editor.MouseTargetType.GUTTER_LINE_DECORATIONS;
      patchEditorTabRef.current(propsPathRef.current, { hudGutterHover: overGutter });
    });
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => {
      void saveRef.current(editor.getValue());
    });
    // Bookmarks: Ctrl+Alt+K toggles the caret line, Ctrl+Alt+Shift+Up/Down walks
    // the marks. Shift is required because Monaco already owns
    // Ctrl+Alt+Up/Down for multi-cursor insert above/below.
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyMod.Alt | monaco.KeyCode.KeyK, () => {
      const pos = editor.getPosition();
      if (!pos) return;
      useBookmarkStore.getState().toggle(propsPathRef.current, pos.lineNumber);
    });
    const stepBookmark = (direction: 1 | -1) => {
      const lines = bookmarkLinesFor(useBookmarkStore.getState().bookmarks, propsPathRef.current);
      if (lines.length === 0) return;
      const current = editor.getPosition()?.lineNumber ?? 0;
      const target = direction > 0
        ? lines.find((line) => line > current) ?? lines[0]
        : [...lines].reverse().find((line) => line < current) ?? lines[lines.length - 1];
      editor.revealLineInCenter(target);
      editor.setPosition({ lineNumber: target, column: 1 });
      editor.focus();
    };
    editor.addCommand(
      monaco.KeyMod.CtrlCmd | monaco.KeyMod.Alt | monaco.KeyMod.Shift | monaco.KeyCode.DownArrow,
      () => stepBookmark(1),
    );
    editor.addCommand(
      monaco.KeyMod.CtrlCmd | monaco.KeyMod.Alt | monaco.KeyMod.Shift | monaco.KeyCode.UpArrow,
      () => stepBookmark(-1),
    );
    // Inline AI entry point. The overlay owns the prompt and the apply step.
    editor.addCommand(
      monaco.KeyMod.CtrlCmd | monaco.KeyMod.Alt | monaco.KeyCode.KeyI,
      () => window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind: 'inline' } })),
    );

    // Editor-level font scaling. monaco ships its own fontZoom* actions, but
    // they only mutate an in-memory zoom on the editor instance: it is not
    // persisted, not shared with Settings, and lost on every tab switch. These
    // keys move the persisted editorZoom multiplier instead - the same value
    // Settings ? Editor writes, and the only one that survives a restart.
    const zoomStep = (direction: 1 | -1) => () => {
      useEditorSettings.getState().zoomBy(direction);
    };
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Equal, zoomStep(1));
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.NumpadAdd, zoomStep(1));
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Minus, zoomStep(-1));
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.NumpadSubtract, zoomStep(-1));
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Digit0, () => {
      useEditorSettings.getState().resetEditorZoom();
    });

    // Multi-cursor entry points. monaco 0.56 already binds Ctrl+D
    // (addSelectionToNextFindMatch) and Ctrl+Shift+L (selectHighlights), but
    // both are defaults inside the multicursor contrib - binding them here makes
    // the promise Settings ? Editor shows a property of this surface, and adds
    // the "cursor at every line end" binding the docs list.
    const runMonacoAction = (id: string) => () => {
      void editor.getAction(id)?.run();
    };
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyD, runMonacoAction('editor.action.addSelectionToNextFindMatch'));
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyMod.Shift | monaco.KeyCode.KeyL, runMonacoAction('editor.action.selectHighlights'));
    editor.addCommand(monaco.KeyMod.Shift | monaco.KeyMod.Alt | monaco.KeyCode.KeyI, runMonacoAction('editor.action.insertCursorAtEndOfEachLineSelected'));

    // Whole-line selection, first-class on this surface. Ctrl+L expands the
    // selection to whole lines (then by one line per press) — the VS Code
    // chord Monaco core also binds to its expandLineSelection action with
    // equivalent semantics, so whichever binding Monaco resolves the result
    // is a whole-line range, and the decoration sync paints the row. Alt+L
    // selects only the caret's line, collapsing any wider selection to it.
    // Both include the line's newline (see lib/editor/lineSelection.ts);
    // Ctrl+Shift+L above keeps Monaco's selectOccurrences — a different job.
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyL, expandSelection);
    editor.addCommand(monaco.KeyMod.Alt | monaco.KeyCode.KeyL, () => {
      const pos = editor.getPosition();
      if (pos) selectWholeLine(pos.lineNumber);
    });

    // Alt+Z - the muscle-memory shortcut for word wrap. Persisted, so it also
    // shows up in Settings ? Editor and survives a restart.
    editor.addCommand(monaco.KeyMod.Alt | monaco.KeyCode.KeyZ, () => {
      useEditorSettings.getState().toggleWordWrap();
    });

    // Peek. monaco's `ReferencesController` is what renders the peek, and the
    // provider it consults is the `ReferenceProvider` `registerLspProviders`
    // already registered from `getLspClient().getReferences` — so the results
    // are the same ones the list below shows, and there is no second navigation
    // path to keep in step.
    //
    // F12 peeks the DEFINITION (monaco's own action, whose default key is
    // Shift+F12-free "go to definition"); Ctrl+Shift+F12 peeks every REFERENCE.
    // Both are peeks rather than jumps on purpose: a reference search routinely
    // lands in another file, and replacing the buffer you are reading to read a
    // one-line occurrence is the wrong trade.
    const peekReferences = () => { void peekReferencesRef.current(editor); };
    editor.addCommand(monaco.KeyCode.F12, () => {
      void editor.getAction('editor.action.peekDefinition')?.run();
    });
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyMod.Shift | monaco.KeyCode.F12, peekReferences);
    // Find all references, into the docked list. Bound here rather than only in
    // the context menu so the keyboard and the mouse reach the same thing.
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyMod.Shift | monaco.KeyCode.KeyK, () => {
      void runFindUsagesRef.current();
    });
    // Toggle the diff, so the keyboard reaches it too.
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyMod.Shift | monaco.KeyCode.KeyD, () => {
      void toggleDiffRef.current();
    });
    // Escape leaves the references list, then the diff - in that order, because
    // the list is the thing on top. monaco gives Escape to the editor, so this
    // is the only way out of either surface with the keyboard.
    editor.addCommand(monaco.KeyCode.Escape, () => {
      if (usagesOpenRef.current) { setUsages(null); return; }
      if (inDiffModeRef.current) setDiffSession(null);
    });

    // Right-click opens the HARU menu instead of the browser's. monaco's own
    // context menu is disabled in the options (it does not preventDefault, so
    // the native menu would otherwise appear), and preventDefault here is what
    // actually suppresses it.
    editor.onContextMenu((e) => {
      e.event.preventDefault();
      if (!isEditorAlive(editor)) return;
      const browserEvent = e.event.browserEvent as MouseEvent | undefined;
      setEditorMenu({
        x: browserEvent?.clientX ?? e.event.posx,
        y: browserEvent?.clientY ?? e.event.posy,
        editor,
      });
    });
    // Any edit invalidates the anchor the menu was opened at.
    const closeMenuOnChange = editor.onDidChangeModelContent(() => {
      setEditorMenu(null);
    });
    // Focus is the user's own signal that this surface just became visible, which
    // is exactly when stale font metrics are most obvious - and the moment the
    // content visibly snaps back to correct in the collapsed-lines report. The
    // optional call keeps a surface without the hook (a test double, an editor
    // proxy) from turning a metrics nudge into a broken mount.
    const remeasureOnFocus = editor.onDidFocusEditorText?.(() => {
      remeasureEditorFonts(editor);
    });
    // The swap subscription, in the same list, because it has the same lifetime
    // and the same "the array is replaced on every mount" caveat.
    const onSwap = registerSwapHandlerRef.current(editor);
    const perEditor: monaco.IDisposable[] = [closeMenuOnChange];
    if (onSwap) perEditor.push(onSwap);
    if (remeasureOnFocus) perEditor.push(remeasureOnFocus);
    menuDisposablesRef.current = perEditor;

    // First blame fetch for this freshly mounted editor (effects that ran
    // before mount found no editor instance and skipped).
    scheduleBlameRef.current(600);
    // …and the first working-tree read, on the same reasoning.
    scheduleChangedLinesRef.current(propsPathRef.current, 600);
    // The selection restored at mount (above) may already cover whole lines.
    syncSelectedLineDecorationsRef.current();

    // Fix tab-switch truncation: when the editor mounts after a tab switch,
    // its container may not have finished its CSS layout yet (the parent flex
    // box is transitioning). Force a layout call after a frame to ensure the
    // editor renders at the correct size (prevents the "single line" bug when
    // switching tabs quickly).
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        layoutToHost();
      });
    });
    // The packaged app can restore its persisted panel geometry after the two
    // initial frames, and a pane revealed from display:none only gains a size
    // once it is painted. Poll frames until the host actually measures, so the
    // editor, minimap, selection overlay and blame HUD all end up in the same
    // coordinate space. Bounded so it can never spin on a never-sized host.
    let settleFrames = 0;
    const settleToHost = () => {
      const host = editorHostRef.current;
      if (host && host.clientWidth > 0 && host.clientHeight > 0) {
        layoutToHost();
        patchEditorTabRef.current(propsPathRef.current, {});
        return;
      }
      settleFrames += 1;
      if (settleFrames < 30) settleRafRef.current = requestAnimationFrame(settleToHost);
    };
    settleRafRef.current = requestAnimationFrame(settleToHost);

    // A late font swap - the editor's own fontFamily setting, or a face that was
    // still loading when the editor was created - reflows glyph advances without
    // resizing the host, so monaco's cached fontInfo, the layout derived from it
    // and the HUD's cached coordinates all need a nudge. Note what this can and
    // cannot do: monaco 0.56 derives `fontInfo.lineHeight` from the `lineHeight`
    // option alone (fontInfo.js `FontInfo._create`, clamped to
    // MINIMUM_LINE_HEIGHT) and measures only glyph WIDTHS, from a container it
    // appends to `document.body` (charWidthReader.js) - so a face that arrives
    // late skews the horizontal metrics and cannot collapse the vertical ones.
    // That is why the reveal path below re-measures as well, and why it is the
    // re-measure rather than the layout that is load-bearing there.
    void document.fonts?.ready.then(
      () => {
        remeasureEditorFonts(editor);
        patchEditorTabRef.current(propsPathRef.current, {});
        reportEditorMetrics(editor, 'fonts:ready', propsPathRef.current);
      },
      () => {
        /* ready never rejects in practice; a failure here must not surface */
      },
    );
  };

  // Ctrl+S / the toolbar button both land here, and both may be pressed after a
  // swap - so the FILE is read from a ref, not from the render that registered
  // the command. A save already in flight guards its own file only, so a slow
  // write of A can never swallow a Ctrl+S in B.
  const save = async (text?: string) => {
    const p = propsPathRef.current;
    if (saveInFlightRef.current.has(p)) return; // double-save race guard
    saveInFlightRef.current.add(p);
    patchEditorTabRef.current(p, { saving: true });
    try {
      const model = editorRef.current?.getModel() ?? null;
      const live = model && !model.isDisposed() ? editorRef.current!.getValue() : undefined;
      let value = text ?? live ?? content;
      // Format-on-save: apply LSP formatting edits to the model (undoable)
      // BEFORE reading the value that gets written to disk. A formatter that
      // throws or is absent must never block the write.
      const saveExt = extForName(p);
      const saveUri = pathToUri(p);
      if (
        model &&
        !model.isDisposed() &&
        saveExt &&
        getLspClient().isRunning(saveExt) &&
        useEditorSettings.getState().formatOnSave &&
        (text === undefined || text === model.getValue())
      ) {
        try {
          const edits = (await getLspClient().formatDocument(saveExt, saveUri)) as LspTextEdit[];
          if (Array.isArray(edits) && edits.length > 0 && pushLspTextEditsToModel(model, edits)) {
            value = model.getValue(); // reflect formatted text
          }
        } catch {
          /* formatting is best-effort - never block the save */
        }
      }
      await invoke('fs_write_file', { path: p, content: value, sandboxRoot: sandboxRoot() });
      // Only now is the buffer on disk: the dirty dot is cleared exclusively
      // after a successful write, so a failure leaves it lit.
      // The tab's stored text is the hot-exit copy and now equals disk - write
      // it through before dropping the dirty flag, which is what stops the
      // pending debounced flush from resurrecting a stale buffer.
      liveBuffersRef.current.set(p, value);
      flushHotExitRef.current(p);
      markTabClean(p);
      addNotification('Saved', 'success');
      notifyUserSave(p, value);
      // Save changed what's on disk ? both caches must re-query.
      invalidateSymbols(p);
      if (useEditorSettings.getState().gitBlame) scheduleBlameRef.current(200);
      // …and so do the changed-line marks: a save is the one moment the working
      // tree moves under the surface, so the "+N -M changed" count and the
      // line washes are re-derived here rather than on a timer.
      if (inDiffModeRef.current) {
        const session = diffSessionRef.current;
        if (session && session.path === p) void openDiff(p);
      } else {
        scheduleChangedLinesRef.current(p, 200);
      }
      // …and so do the conflict bands, when this file is one: saving a
      // conflicted file is how the manual path resolves the last region, so the
      // list is re-read from the backend instead of being cleared on the save.
      const conflicts = useConflictStore.getState();
      if (conflicts.files.some((file) => file.path === p)) {
        void conflicts.refresh(conflicts.dir || useStore.getState().currentDir);
      }
    } catch (e: unknown) {
      markTabDirty(p);
      addNotification(`Save failed: ${String(e)}`, 'error');
    } finally {
      patchEditorTabRef.current(p, { saving: false });
      saveInFlightRef.current.delete(p);
    }
  };
  saveRef.current = save;

  const handleCopy = async () => {
    const p = propsPathRef.current;
    try {
      await navigator.clipboard.writeText(editorRef.current?.getValue() ?? content);
      patchEditorTabRef.current(p, { copied: true });
      setTimeout(() => patchEditorTabRef.current(p, { copied: false }), 1500);
    } catch {
      addNotification('Copy failed', 'error');
    }
  };

  const jumpToCrumb = (line: number) => {
    const editor = editorRef.current;
    if (!editor) return;
    editor.revealLineInCenter(line);
    editor.setPosition({ lineNumber: line, column: 1 });
    editor.focus();
  };

  const crumbBaseStyle: CSSProperties = {
    fontSize: 'var(--font-2xs)',
    fontFamily: 'var(--font-mono)',
    cursor: 'pointer',
    whiteSpace: 'nowrap',
    padding: '0 4px',
    borderRadius: 'var(--radius-sm)',
    background: 'transparent',
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      {/* The header row. `overflow-x: auto` with a hidden scrollbar is the whole
          overflow story: a split pane at 15% cannot fit the language chip, the
          line count, the zoom, the agent banner and four buttons, and the
          previous layout had every one of them at `flex-shrink: 0` inside a row
          with no overflow - so the save control was simply pushed out of the
          pane, on a file that had unsaved changes, with no way to scroll to it.
          Every child is `flex-shrink: 0` (they are all controls or facts, none
          of them should squash) and the row scrolls instead. */}
      <div
        data-testid="haru-editor-toolbar"
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          padding: '6px 14px',
          borderBottom: '1px solid var(--border-subtle)',
          flexShrink: 0,
          background: 'var(--bg-surface)',
          minWidth: 0,
          overflowX: 'auto',
          overflowY: 'hidden',
          scrollbarWidth: 'none',
        }}
      >
        {/* The unsaved affordance is a CONTROL, not a decoration: it saves the
            bound file, and it is lit from the per-file record in
            `useEditorTabStore`, so it re-arms on every model swap instead of
            surviving as whatever the previous tab left behind. */}
        {dirty && (
          <button
            type="button"
            data-testid="haru-dirty-dot"
            className="editor-action-btn"
            onClick={() => void saveRef.current()}
            disabled={saving}
            role="status"
            aria-label="Unsaved changes - save (Ctrl+S)"
            title="Unsaved changes - save (Ctrl+S)"
            style={{ padding: 4, marginLeft: -4 }}
          >
            <span style={{ display: 'block', width: 7, height: 7, borderRadius: 'var(--radius-circle)', background: 'var(--accent)' }} />
          </button>
        )}
        {/* The absolute path used to be printed here full-width. The tab label
            and the breadcrumb's first crumb already name the file, and the
            breadcrumb's title carries the full path, so this is just the
            flex-grow spacer that keeps the action cluster right-aligned. */}
        <div style={{ flex: 1, minWidth: 0 }} />
        {changedForPath && (changedForPath.added > 0 || changedForPath.removed > 0) && (
          <span
            data-testid="haru-changed-count"
            title="Lines changed on disk since the last commit"
            style={{ display: 'inline-flex', gap: 5, flexShrink: 0, fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)' }}
          >
            <span style={{ color: 'var(--success)' }}>+{changedForPath.added}</span>
            <span style={{ color: 'var(--error)' }}>-{changedForPath.removed}</span>
          </span>
        )}
        {inDiffMode ? (
          <>
            <span
              data-testid="haru-diff-chip"
              style={{ display: 'inline-flex', alignItems: 'center', gap: 5, flexShrink: 0, fontSize: 'var(--font-2xs)', color: 'var(--accent)' }}
              title={`Comparing ${name} with the last commit`}
            >
              <PhosphorIcon icon={GitCompareIcon} size={12} strokeWidth={1.5} color="var(--accent)" />
              comparing with HEAD
            </span>
          </>
        ) : (
          <>
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: 'var(--font-mono)', flexShrink: 0 }}>{lineCount} lines</span>
            {/* Last-change readout, in the chrome row rather than floating over
                the text. It is a <button> because it opens the Git panel: as an
                overlay with `pointer-events: none` it was pure obstruction, and
                as a chip it is chrome the user can act on. The commit summary
                has nowhere to fit in a 26px row, so it is the tooltip - which
                is also where a hovering eye expects it. */}
            {!inDiffMode && gitBlameOn && gitBlameHudOn && hudEntry && !hudTyping && !hudGutterHover && (
              <button
                type="button"
                data-testid="haru-blame-chip"
                onClick={() => openBlameCommit()}
                title={`${hudEntry.summary || '(no commit message)'}\n${hudEntry.author?.trim() || 'Unknown'} · ${blameRelativeTime(hudEntry.author_time)} · ${hudEntry.sha.slice(0, 7)}\nClick to open Source Control commit`}
                style={{
                  display: 'inline-flex', alignItems: 'center', gap: 5,
                  flexShrink: 1, minWidth: 0, maxWidth: '22rem',
                  padding: '1px 7px', borderRadius: 'var(--radius-sm)',
                  border: '1px solid var(--border-subtle)',
                  background: 'var(--bg-card)',
                  fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)',
                  color: 'var(--text-muted)', cursor: 'pointer',
                  transition: 'border-color 0.12s ease-out, color 0.12s ease-out',
                }}
              >
                <span
                  className="haru-blame-hud-dot"
                  data-age={
                    blameAgeClass(hudEntry.author_time, Date.now() / 1000).replace('haru-blame-age-', '') as
                      | 'fresh'
                      | 'recent'
                      | 'month'
                      | 'year'
                      | 'old'
                  }
                />
                <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                  {hudEntry.author?.trim() || 'Unknown'}
                </span>
                <span style={{ color: 'var(--text-faint, var(--text-dim))', flexShrink: 0 }}>
                  {blameRelativeTime(hudEntry.author_time)}
                </span>
              </button>
            )}
            {editorSettings.editorZoom !== 1 && (
              <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: 'var(--font-mono)', flexShrink: 0 }} title="Editor zoom (Ctrl+0 resets)">
                {Math.round(editorSettings.editorZoom * 100)}%
              </span>
            )}
            <button className="editor-action-btn" onClick={toggleMinimap} title={minimapOn ? 'Hide minimap' : 'Show minimap'}>
              <PhosphorIcon icon={ViewIcon} size={13} strokeWidth={1.5} color={minimapOn ? 'var(--accent)' : 'currentColor'} />
            </button>
            <button className="editor-action-btn" onClick={() => patchTab(path, { editMode: !editMode })} title={editMode ? 'Switch to read-only' : 'Enable editing'}>
              {editMode ? <PhosphorIcon icon={ViewIcon} size={13} strokeWidth={1.5} color="currentColor" /> : <PhosphorIcon icon={PencilEdit01Icon} size={13} strokeWidth={1.5} color="currentColor" />}
            </button>
            <button className="editor-action-btn" onClick={() => void handleCopy()} title="Copy">
              {copied ? <PhosphorIcon icon={Tick01Icon} size={13} strokeWidth={1.5} color="var(--accent)" /> : <PhosphorIcon icon={Copy01Icon} size={13} strokeWidth={1.5} color="currentColor" />}
            </button>
          </>
        )}
        {gitFileHistoryOn && (
          <button
            type="button"
            className="editor-action-btn"
            onClick={() => window.dispatchEvent(new CustomEvent('haru:gitlens-file-history'))}
            title="View File Git History (GitLens)"
            aria-label="View File Git History"
          >
            <PhosphorIcon icon={Clock01Icon} size={13} strokeWidth={1.5} color="currentColor" />
          </button>
        )}
        <button
          type="button"
          className="editor-action-btn"
          data-testid="haru-diff-toggle"
          onClick={() => void toggleDiffRef.current()}
          disabled={diffBusy}
          title={inDiffMode ? 'Close the diff (Esc)' : 'Compare with the last commit (Ctrl+Shift+D)'}
          aria-label={inDiffMode ? 'Close the diff' : 'Compare with the last commit'}
        >
          <PhosphorIcon icon={GitCompareIcon} size={13} strokeWidth={1.5} color={inDiffMode ? 'var(--accent)' : 'currentColor'} />
        </button>
        {/* Always mounted, disabled when clean. A conditionally mounted control is
            a control that MOVES: the row above is a flex line, so the save
            button appearing shifts everything left of it, and its absence
            removes the only escape from an unsaved buffer in a narrow pane. */}
        <button
          type="button"
          className="editor-action-btn"
          data-testid="haru-save"
          onClick={() => void saveRef.current()}
          disabled={saving || !dirty}
          title="Save (Ctrl+S)"
          aria-label="Save"
        >
          <PhosphorIcon icon={FloppyDiskIcon} size={13} strokeWidth={1.5} color={dirty ? 'var(--accent)' : 'currentColor'} />
        </button>
        <AnimatePresence>
          {agentRunId !== null && (
            <motion.span
              key="agent-writing-chip"
              initial={{ opacity: 0, scale: 0.9 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: 0.9 }}
              transition={{ duration: 0.15 }}
              className="haru-agent-write-banner"
              style={{ position: 'static', top: 'auto', right: 'auto' }}
            >
              <Loader size={3} gap={2} />
              <span>Haru is writing</span>
            </motion.span>
          )}
        </AnimatePresence>
      </div>
      {crumbs.length > 0 && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 6,
            padding: '3px 14px',
            borderBottom: '1px solid var(--border-subtle)',
            background: 'var(--bg-base)',
            flexShrink: 0,
            overflowX: 'auto',
            overflowY: 'hidden',
            scrollbarWidth: 'thin',
          }}
        >
          <span onClick={() => jumpToCrumb(1)} title={path} style={{ ...crumbBaseStyle, color: 'var(--text-muted)' }}>
            {name}
          </span>
          {crumbs.map((c, i) => (
            <span key={`${i}-${c.line}-${c.name}`} style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
              <span style={{ fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-faint, var(--text-dim))' }}>›</span>
              <span
                onClick={() => jumpToCrumb(c.line + 1)}
                title={`Jump to ${c.name}`}
                style={{ ...crumbBaseStyle, color: crumbColorForKind(c.kind) }}
              >
                {c.name}
              </span>
            </span>
          ))}
        </div>
      )}
      <div ref={editorHostRef} style={{ flex: 1, minHeight: 0, minWidth: 0, width: '100%', position: 'relative' }}>
        {/* THE MODE SWITCH. Exactly one of these two is ever mounted, and the one
            that is not is UNMOUNTED rather than hidden - which is the whole
            point. Two editors, one of them `display: none`, is the arrangement
            that produced the collapsed-view report: monaco measures its font
            metrics once at creation, and an editor created in a 0x0 host is born
            with metrics `layout()` cannot repair. Mutually exclusive rendering
            means at most one monaco view model exists at a time, and it is always
            in the one visible host.

            The file editor is mounted with `keepCurrentModel`, so unmounting it
            for the diff leaves the model - and therefore any unsaved buffer - in
            monaco's registry, and restores the outgoing view state into the
            library's cache so the round trip is invisible. */}
        {inDiffMode && diffSession ? (
          <EditorDiffView
            path={diffSession.path}
            fileName={name}
            originalText={diffSession.original}
            modifiedText={diffSession.modified}
            added={diffSession.added}
            removed={diffSession.removed}
            modifiedNote={diffSession.modifiedNote}
            sideBySide={diffSideBySide}
            onSideBySideChange={setDiffSideBySide}
            refreshing={diffBusy}
            onRefresh={() => void openDiff(path)}
          />
        ) : (
          <Editor
            theme={activeHaruThemeName()}
            // THE swap. `path` is the model registry key: change it and
            // @monaco-editor/react calls setModel() on the live editor, saving
            // and restoring view state around the call. `defaultValue` seeds a
            // model only at creation, so it never re-seeds on a swap.
            path={modelUri}
            defaultValue={content}
            language={languageId}
            width="100%"
            height="100%"
            saveViewState
            // Diff mode unmounts this editor. Without this flag the library
            // disposes the attached model on the way out, which is how a
            // half-remembered refactor once threw away a dirty buffer: the model
            // registry is keyed by URI, so a disposed key means the next open
            // re-creates an EMPTY model and the text is gone.
            keepCurrentModel
            onMount={handleMount}
            onChange={handleChange}
            options={editorOptions}
          />
        )}
        {/* The blame readout that used to be an overlay here now lives in this
            editor's chrome row, beside the language badge - see `haru-blame-
            chip`. It was tried above the caret and then bottom-left, and both
            covered code, because any overlay inside the monaco host sits on top
            of the text. Only chrome can avoid that. */}
        {/* Vim's mode/ex-command bar. monaco-vim writes into this node; it is
            empty and invisible until that layer is actually loaded. */}
        <div ref={vimStatusRef} className="haru-vim-status" aria-live="polite" />
        <EditorConflictPrompt path={path} fileName={name} />
        <GitLensHistoryDrawer request={historyDrawer} onClose={() => setHistoryDrawer(null)} />
        {usagesOpen && usages && (
          <EditorFindUsages
            originPath={path}
            symbol={usages.symbol}
            groups={usages.groups}
            loading={usages.ok === null}
            failed={usages.ok === false}
            onClose={closeUsages}
          />
        )}
        {aiRequest && (
          <InlineAssistant
            kind={aiRequest.kind}
            path={aiRequest.path}
            language={aiRequest.language}
            running={aiLoading}
            result={aiResult}
            error={aiError}
            model={aiModel}
            onRun={(prompt) => void runAi(prompt)}
            onApply={applyAi}
            onClose={() => {
              if (aiLoading) return;
              setAiRequest(null);
              setAiResult(null);
              setAiError(null);
              setAiModel(null);
            }}
          />
        )}
      </div>
      {/* Portalled to <body>: a `position: fixed` menu inside the editor host
          would be laid out against any transformed ancestor instead of the
          viewport, and the host is nested in three resizable dock cards. */}
      {editorMenu &&
        createPortal(
          <EditorContextMenu
            x={editorMenu.x}
            y={editorMenu.y}
            path={path}
            fileName={name}
            ext={ext}
            uri={modelUri}
            editor={editorMenu.editor}
            readOnly={editorOptions.readOnly === true}
            onToggleDiff={() => void toggleDiffRef.current()}
            onFindUsages={() => void runFindUsagesRef.current()}
            onPeekReferences={() => {
              if (editorMenu.editor) void peekReferencesRef.current(editorMenu.editor);
            }}
            onAiAction={(kind) => {
              window.dispatchEvent(new CustomEvent('haru:ai-action', { detail: { kind } }));
            }}
            onClose={() => setEditorMenu(null)}
          />,
          document.body,
        )}
    </div>
  );
}

export function disposeMonacoForPath(path: string) {
  flushPendingDidChange(path);      // flush before removing from openedPaths
  const uri = monaco.Uri.parse(pathToUri(path));
  const m = monaco.editor.getModel(uri);
  // The close is decided by the opened-paths latch, not by the model. A tab can
  // be closed while its model is already gone (the diff path keeps models, a
  // project reset disposes them) and a document left open on the server makes
  // the next `didOpen` for the same URI a duplicate.
  const wasOpened = openedPaths.delete(path);
  const ext = detectExt(path);
  if (ext && (wasOpened || m)) void getLspClient().didClose(ext, pathToUri(path));
  if (m) m.dispose();
  openedPaths.delete(path);
  // The tab is going away, so its per-file state must go with it: the dirty
  // affordance, the breadcrumbs, the blame HUD and the recorded view state all
  // describe a file that no longer has a tab. Every close path in the app
  // funnels through here (tab chrome, Ctrl+W, the unsaved-changes dialog, the
  // explorer rename and delete).
  useEditorTabStore.getState().dropEditorTab(path);
  useStore.getState().setFileDirty(path, false);
}

export default memo(MonacoEditor);
