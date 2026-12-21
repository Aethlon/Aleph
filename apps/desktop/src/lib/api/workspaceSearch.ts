// Workspace-wide search & replace - typed client for the Rust `ws_search`
// module (backend/src/ws_search/).
//
// The backend streams: `workspace_search_start` returns immediately, then
// `haru:search-hits` (append-only hit chunks) and `haru:search-progress`
// (counters + the terminal event) carry the same `requestId`. This module owns
// three things and nothing else:
//
//   1. the wire types,
//   2. `searchReducer` — a PURE fold of the event stream into UI state, so
//      "a superseded request's late hits are dropped" and "the cap holds" are
//      unit-testable without a Tauri runtime, and
//   3. `SearchController` — the imperative shell that starts a request, kills
//      it on cancel, and routes events through the reducer.
//
// Hit positions are 1-based UTF-16 offsets so they map directly onto Monaco
// columns; `filePath` values are RELATIVE forward-slash paths that callers join
// with the project root themselves.
import { invoke } from '../transport';
// NOT migrated to the facade yet: SearchController's listeners are driven by
// features/search/__tests__/SearchPanel.test.tsx, which mocks the raw event
// module. The transport refuses to listen outside Tauri (pinned by
// tauri.test.ts), so the call site and that test have to move together.
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
// Type-only: erased at build time, so the controller never pulls Monaco into a
// graph that does not already have the editor open.
import type { editor } from 'monaco-editor';

// -- Constants ----------------------------------------------------------------

/** Mirrors `ws_search::DEFAULT_MAX_RESULTS`. */
export const DEFAULT_MAX_RESULTS = 20_000;
/** Mirrors `ws_search::HARD_MAX_RESULTS` — a client cannot ask for more. */
export const HARD_MAX_RESULTS = 50_000;

/**
 * Tauri v2 rejects dots in event names, so the bus names
 * `haru:search.hits` / `haru:search.progress` arrive here hyphenated
 * (sanitized in `backend/src/event_bus.rs`).
 */
export const SEARCH_HITS_EVENT = 'haru:search-hits';
export const SEARCH_PROGRESS_EVENT = 'haru:search-progress';

// -- Wire types ---------------------------------------------------------------

/** Which engine actually ran. `walker` is the degraded fallback. */
export type WsSearchEngine = 'ripgrep' | 'walker' | 'selection';

/**
 * Where to search. `files` is the "open editors" scope; `selection` is
 * "search in selection" and carries the *buffer* text so a selection inside a
 * dirty buffer searches what the user is actually looking at.
 */
export type WsSearchScope =
  | { kind: 'workspace' }
  | { kind: 'files'; paths: string[] }
  | { kind: 'selection'; path: string; startLine: number; endLine: number; text?: string };

export interface WsSearchParams {
  root: string;
  query: string;
  regex?: boolean;
  caseSensitive?: boolean;
  wholeWord?: boolean;
  includeGlobs?: string[];
  excludeGlobs?: string[];
  maxResults?: number;
  scope?: WsSearchScope;
}

export interface WsSearchHit {
  filePath: string;
  line: number; // 1-based
  column: number; // 1-based, UTF-16 code units
  endColumn: number;
  lineText: string;
}

/** A per-file problem the user should know about - never a match. */
export interface WsSearchWarning {
  kind: 'permission-denied' | 'binary' | 'missing' | 'out-of-scope' | 'error' | 'io' | 'walker' | string;
  message: string;
  file?: string;
}

/** `haru:search-progress` payload. `done` marks the terminal event. */
export interface WsSearchProgress {
  requestId: string;
  engine: WsSearchEngine;
  filesScanned: number;
  matches: number;
  done: boolean;
  cancelled: boolean;
  truncated: boolean;
  maxResults: number;
  elapsedMs: number;
  warnings: WsSearchWarning[];
}

/** `haru:search-hits` payload - append-only, never cumulative. */
export interface WsSearchHitsEvent {
  requestId: string;
  hits: WsSearchHit[];
}

/** Returned by `workspace_search_start` once the request is accepted. */
export interface WsSearchStarted {
  requestId: string;
  engine: WsSearchEngine;
  maxResults: number;
}

export interface WsSearchCapabilities {
  ripgrep: boolean;
  // `Option<String>` on the wire: absent fields serialize as `null`, not
  // `undefined`, so the types say so rather than lying about the payload.
  ripgrepPath?: string | null;
  ripgrepVersion?: string | null;
  /** Why the walker is in use, when it is. `null` on the ripgrep path. */
  fallbackReason?: string | null;
  defaultMaxResults: number;
  hardMaxResults: number;
}

export interface WsCancelOutcome {
  cancelled: boolean;
  killedPid?: number;
  state: string;
}

export interface WsReplaceParams extends Omit<WsSearchParams, 'maxResults' | 'scope'> {
  replacement: string;
  dryRun?: boolean;
}

export interface WsReplaceReport {
  dryRun: boolean;
  totalReplacements: number;
  failed: Array<{ path: string; error: string }>;
  files: Array<{ path: string; replacements: number }>;
}

/** Search hits grouped by file, preserving first-appearance order. */
export interface WsFileGroup {
  file: string;
  hits: WsSearchHit[];
}

// -- Reducer (pure) -----------------------------------------------------------

export interface SearchState {
  /** Id of the only request whose events are allowed to mutate this state. */
  requestId: string | null;
  engine: WsSearchEngine | null;
  hits: WsSearchHit[];
  filesScanned: number;
  matches: number;
  running: boolean;
  done: boolean;
  cancelled: boolean;
  truncated: boolean;
  maxResults: number;
  elapsedMs: number;
  warnings: WsSearchWarning[];
  error: string | null;
}

export type SearchAction =
  | { type: 'start'; requestId: string; maxResults: number; engine?: WsSearchEngine }
  | { type: 'engine'; requestId: string; engine: WsSearchEngine }
  | { type: 'hits'; requestId: string; hits: WsSearchHit[] }
  | { type: 'progress'; progress: WsSearchProgress }
  | { type: 'error'; requestId: string; error: string }
  | { type: 'reset' };

export const initialSearchState: SearchState = {
  requestId: null,
  engine: null,
  hits: [],
  filesScanned: 0,
  matches: 0,
  running: false,
  done: false,
  cancelled: false,
  truncated: false,
  maxResults: DEFAULT_MAX_RESULTS,
  elapsedMs: 0,
  warnings: [],
  error: null,
};

/** Clamp a caller-supplied cap into the backend's accepted range. */
export function clampMaxResults(requested: number | undefined): number {
  if (!requested || requested <= 0) return DEFAULT_MAX_RESULTS;
  return Math.min(requested, HARD_MAX_RESULTS);
}

/**
 * Fold one event into the state.
 *
 * Two invariants, and they are the whole point of this being a pure function:
 *
 *   * **Only the live request may mutate.** A cancel followed immediately by a
 *     new search means the old `rg` can still be draining its pipe; its
 *     `haru:search-hits` chunks carry the *old* requestId and are dropped on
 *     the floor here, so a slow search can never repaint a newer one.
 *   * **The cap holds client-side too.** The backend already stops at its cap;
 *     enforcing it here means a hostile or buggy stream cannot grow the array
 *     without bound in the renderer.
 */
export function searchReducer(state: SearchState, action: SearchAction): SearchState {
  switch (action.type) {
    case 'reset':
      return { ...initialSearchState };

    case 'start': {
      const maxResults = clampMaxResults(action.maxResults);
      return {
        ...initialSearchState,
        requestId: action.requestId,
        maxResults,
        engine: action.engine ?? null,
        running: true,
      };
    }

    case 'engine': {
      if (!state.requestId || state.requestId !== action.requestId) return state;
      if (state.engine === action.engine) return state;
      return { ...state, engine: action.engine };
    }

    case 'hits': {
      if (!state.requestId || state.requestId !== action.requestId) return state;
      if (!state.running) return state;
      const room = state.maxResults - state.hits.length;
      if (room <= 0) {
        // Already at the cap - record it rather than growing the array.
        return state.truncated ? state : { ...state, truncated: true };
      }
      const accepted = action.hits.slice(0, room);
      const truncated = state.truncated || action.hits.length > accepted.length;
      return {
        ...state,
        hits: state.hits.concat(accepted),
        matches: state.hits.length + accepted.length,
        truncated,
      };
    }

    case 'progress': {
      const p = action.progress;
      if (!state.requestId || state.requestId !== p.requestId) return state;
      return {
        ...state,
        engine: p.engine ?? state.engine,
        filesScanned: p.filesScanned,
        // The backend's counter is authoritative on the terminal event; before
        // that it races the chunked hits, so never let it shrink the count.
        matches: p.done ? p.matches : Math.max(state.matches, p.matches),
        running: !p.done,
        done: p.done,
        cancelled: p.cancelled,
        truncated: p.truncated || state.truncated,
        maxResults: clampMaxResults(p.maxResults || state.maxResults),
        elapsedMs: p.elapsedMs,
        warnings: p.warnings ?? state.warnings,
      };
    }

    case 'error': {
      if (state.requestId && state.requestId !== action.requestId) return state;
      return { ...state, running: false, done: true, error: action.error };
    }

    default:
      return state;
  }
}

// -- Commands -----------------------------------------------------------------

export function workspaceSearchCapabilities(): Promise<WsSearchCapabilities> {
  return invoke<WsSearchCapabilities>('workspace_search_capabilities');
}

export function workspaceSearchStart(
  params: WsSearchParams,
  requestId: string,
): Promise<WsSearchStarted> {
  return invoke<WsSearchStarted>('workspace_search_start', { params, requestId });
}

export function workspaceSearchCancel(requestId: string): Promise<WsCancelOutcome> {
  return invoke<WsCancelOutcome>('workspace_search_cancel', { requestId });
}

/** One-shot search: the whole result set, no streaming, no cancellation. */
export function workspaceSearch(params: WsSearchParams): Promise<WsSearchHit[]> {
  return invoke<WsSearchHit[]>('workspace_search', { params });
}

export function workspaceReplace(params: WsReplaceParams): Promise<WsReplaceReport> {
  return invoke<WsReplaceReport>('workspace_replace', { params });
}

/** Group a flat hit list into per-file buckets without reordering. */
export function groupHitsByFile(hits: WsSearchHit[]): WsFileGroup[] {
  const groups: WsFileGroup[] = [];
  const byPath = new Map<string, WsFileGroup>();
  for (const hit of hits) {
    let group = byPath.get(hit.filePath);
    if (!group) {
      group = { file: hit.filePath, hits: [] };
      byPath.set(hit.filePath, group);
      groups.push(group);
    }
    group.hits.push(hit);
  }
  return groups;
}

// -- Controller ---------------------------------------------------------------

let requestCounter = 0;

/** Monotonic per-process id. The backend keys cancellation on this. */
export function nextRequestId(prefix = 'ws'): string {
  requestCounter += 1;
  return `${prefix}-${requestCounter}-${Date.now().toString(36)}`;
}

export type SearchListener = (state: SearchState) => void;

/**
 * Owns one search lifecycle: start ? stream ? (cancel | finish).
 *
 * The controller is intentionally not a React primitive - the panel keeps it in
 * a ref and subscribes - so it can be unit-tested by driving `dispatch`
 * directly, and so a search survives a re-render.
 */
export class SearchController {
  private state: SearchState = initialSearchState;
  private listeners = new Set<SearchListener>();
  private unlisteners: UnlistenFn[] = [];
  private listening: Promise<void> | null = null;
  private disposed = false;

  getState(): SearchState {
    return this.state;
  }

  subscribe(fn: SearchListener): () => void {
    this.listeners.add(fn);
    fn(this.state);
    return () => {
      this.listeners.delete(fn);
    };
  }

  /** Fold an action and notify. Exposed so tests can drive the stream. */
  dispatch(action: SearchAction): SearchState {
    const next = searchReducer(this.state, action);
    if (next === this.state) return this.state;
    this.state = next;
    for (const fn of this.listeners) fn(next);
    return next;
  }

  private async ensureListening(): Promise<void> {
    if (this.listening) return this.listening;
    this.listening = (async () => {
      this.unlisteners.push(
        await listen<WsSearchHitsEvent>(SEARCH_HITS_EVENT, (e) => {
          this.dispatch({ type: 'hits', requestId: e.payload.requestId, hits: e.payload.hits ?? [] });
        }),
        await listen<WsSearchProgress>(SEARCH_PROGRESS_EVENT, (e) => {
          this.dispatch({ type: 'progress', progress: e.payload });
        }),
      );
    })();
    return this.listening;
  }

  /**
   * Start a search. Any in-flight request is cancelled first, so a slow
   * search cannot keep burning a core after the user typed another character.
   */
  async start(params: WsSearchParams): Promise<WsSearchStarted> {
    await this.cancel();
    await this.ensureListening();
    const requestId = nextRequestId();
    const maxResults = clampMaxResults(params.maxResults);
    // Mark the slot live *before* the IPC round-trip: a search that takes 40ms
    // to be accepted should not leave a stale result set on screen, and a
    // rejection must be attributable to this id.
    this.dispatch({ type: 'start', requestId, maxResults });
    try {
      const started = await workspaceSearchStart({ ...params, maxResults }, requestId);
      // Adopt the engine label only while this request is still the live one —
      // a keystroke during the round-trip starts a newer search.
      if (!this.disposed && this.state.requestId === requestId && started?.engine) {
        this.dispatch({ type: 'engine', requestId, engine: started.engine });
      }
      return started;
    } catch (error) {
      this.dispatch({ type: 'error', requestId, error: String(error) });
      throw error;
    }
  }

  /** Kill the in-flight `rg` process tree. A no-op when nothing is running. */
  async cancel(): Promise<WsCancelOutcome | null> {
    const id = this.state.requestId;
    if (!id || !this.state.running) return null;
    // Detach locally first: `done` arrives asynchronously, and the reducer must
    // stop accepting hits for this id even if the IPC round-trip is slow.
    this.dispatch({
      type: 'progress',
      progress: {
        requestId: id,
        engine: this.state.engine ?? 'ripgrep',
        filesScanned: this.state.filesScanned,
        matches: this.state.matches,
        done: true,
        cancelled: true,
        truncated: this.state.truncated,
        maxResults: this.state.maxResults,
        elapsedMs: this.state.elapsedMs,
        warnings: this.state.warnings,
      },
    });
    try {
      return await workspaceSearchCancel(id);
    } catch {
      // The backend forgets an operation as soon as it finishes, so a cancel
      // that races completion is a no-op by design, not a failure.
      return null;
    }
  }

  reset(): void {
    this.dispatch({ type: 'reset' });
  }

  async dispose(): Promise<void> {
    this.disposed = true;
    await this.cancel();
    this.listeners.clear();
    const pending = this.listening;
    this.listening = null;
    // Reap the unlisteners only after the `listen` promises have settled, or a
    // listener registered between `start` and `dispose` would leak.
    if (pending) await pending.catch(() => {});
    const offs = this.unlisteners;
    this.unlisteners = [];
    for (const off of offs) off();
  }
}

// -- Selection capture ---------------------------------------------------------

/** What "search in selection" needs: the file, the range, and the buffer. */
export interface ActiveSelection {
  /** Absolute path of the file the focused editor is showing. */
  path: string;
  startLine: number;
  endLine: number;
  /** Authoritative buffer text - may hold unsaved edits. */
  text: string;
}

/**
 * Read the focused Monaco editor's selection.
 *
 * Monaco exposes no public "give me the active editor", but `getEditors()` is
 * part of the standalone API surface. Feature-detected: if it ever disappears
 * the caller simply does not offer the selection scope rather than sending a
 * request the backend would reject.
 *
 * `file://` ? path is the inverse of `monacoSetup.pathToUri`, and is why the
 * model URI is the source of truth for `path`.
 */
export async function readActiveSelection(): Promise<ActiveSelection | null> {
  const monaco = await import('monaco-editor');
  const api = monaco.editor as { getEditors?: () => readonly editor.ICodeEditor[] };
  if (typeof api.getEditors !== 'function') return null;
  const editors = api.getEditors();
  if (editors.length === 0) return null;
  const active = editors.find((e) => e.hasTextFocus()) ?? editors[0];
  const model = active.getModel();
  const selection = active.getSelection();
  if (!model || !selection || selection.isEmpty()) return null;
  const uri = model.uri;
  if (uri.scheme !== 'file') return null;
  return {
    path: uri.fsPath,
    startLine: selection.startLineNumber,
    endLine: selection.endLineNumber,
    text: model.getValue(),
  };
}
