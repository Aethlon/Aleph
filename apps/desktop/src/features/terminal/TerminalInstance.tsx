import { useEffect, useRef, useCallback, useMemo, useState } from 'react';
import { Terminal } from 'xterm';
import { FitAddon } from 'xterm-addon-fit';
import { SearchAddon } from 'xterm-addon-search';
import { SerializeAddon } from 'xterm-addon-serialize';
import { WebglAddon } from 'xterm-addon-webgl';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { listen } from '@tauri-apps/api/event';
import { useStore } from '../../store';
import { FONTS } from '../../components/agentic/constants';
import { Loader } from '../../packages/motion';
import {
  terminalCreate,
  terminalWrite,
  terminalResize,
  terminalKill,
  terminalGetLines,
} from '../../lib/api/sessions';
import { createRunningCommandModel, createShellIntegrationParser, setRunningCommand } from './shellIntegration';
import { createWebLinkHandler, installTerminalLinks, type InstalledTerminalLinks } from './terminalLinks';
import { installUnicodeWidth } from './unicodeWidth';
import { createFitScheduler } from './resizeScheduler';
import { takeRestoredGeometry, takeTerminalEnv } from '../../store/terminalStore';
import { PTY_KEY, SCROLLBACK_KEY, type RestoredGeometry } from './sessionPersistence';
import 'xterm/css/xterm.css';
import './terminal.css';

function cssVar(name: string, fallback: string): string {
  if (typeof window === 'undefined') return fallback;
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || fallback;
}

/** Resolve a CSS var through `cssVar`, falling back when unset. */
function pick(resolver: (n: string) => string, name: string, fallback: string): string {
  const v = resolver(name);
  return v || fallback;
}

/**
 * Build the xterm ITheme from the live CSS custom properties. Extracted from
 * creation-time code so the live-theming effect can re-apply it whenever the
 * theme slice changes.
 */
export function buildXtermTheme(resolver: (name: string) => string = (name) => cssVar(name, '')): TerminalThemeShape {
  // `--term-bg` is the theme's dedicated terminal surface (it exists in every
  // theme in `styles/tokens.css`); `--bg-base` is the fallback for custom
  // themes that predate that token. Never hardcode black: that is the exact
  // mismatch this function is responsible for preventing.
  const background = pick(resolver, '--term-bg', '') || pick(resolver, '--bg-base', '#0b0c14');
  const foreground = pick(resolver, '--text-main', '#e4e4e7');
  const accent = pick(resolver, '--accent', '#a78bfa');
  return {
    background,
    foreground,
    cursor: accent,
    selectionBackground: accent + '33',
    // ANSI names that carry meaning (error/success/warning/info) follow the
    // active theme's status tokens; the rest keep tuned neutral defaults.
    // Fixed neutrals: ANSI black must stay darker than the foreground on BOTH
    // light and dark themes, so it cannot follow a text token.
    black: '#505060', brightBlack: '#808090',
    red: pick(resolver, '--error', '#f0676a'),
    brightRed: '#f4898c',
    green: pick(resolver, '--success', '#5ec490'),
    brightGreen: '#86d4aa',
    yellow: pick(resolver, '--warning', '#e0a558'),
    brightYellow: '#edbc80',
    blue: pick(resolver, '--info', '#6ab4f8'),
    brightBlue: '#8ac3f9',
    magenta: '#b48eca', brightMagenta: '#caaede',
    cyan: '#5ecbd8', brightCyan: '#88dce6',
    white: pick(resolver, '--text-main', '#d4d4e0'),
    brightWhite: '#f0f0f5',
  };
}

/**
 * xterm's fit addon throws (or produces nonsense rows/cols) when its host is
 * `display:none` or zero-sized. Hidden tabs and a collapsed dock both hit that
 * state, so every fit goes through this check first.
 */
export function canFitTerminal(host: HTMLElement | null): boolean {
  if (!host || typeof window === 'undefined') return false;
  const style = window.getComputedStyle(host);
  if (style.display === 'none' || style.visibility === 'hidden') return false;
  return host.clientWidth >= 2 && host.clientHeight >= 2;
}

/**
 * The ordering invariant that fixes the blank pane: subscribe to `ptyId`
 * first, spawn second. Exported so a test can pin the order rather than
 * trusting the surrounding effect.
 */
export async function attachThenCreate<T>(
  ptyId: string,
  attach: (id: string) => Promise<void>,
  create: (id: string) => Promise<T>,
  aborted?: () => boolean,
): Promise<T> {
  await attach(ptyId);
  if (aborted?.()) throw new Error('terminal unmounted before spawn');
  return create(ptyId);
}

/** One PTY id per create, minted before the listeners are registered. */
function newPtyId(): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return crypto.randomUUID();
    }
  } catch { /* fall through */ }
  return `pty-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

export interface TerminalThemeShape {
  background: string;
  foreground: string;
  cursor: string;
  selectionBackground: string;
  black: string; brightBlack: string;
  red: string; brightRed: string;
  green: string; brightGreen: string;
  yellow: string; brightYellow: string;
  blue: string; brightBlue: string;
  magenta: string; brightMagenta: string;
  cyan: string; brightCyan: string;
  white: string; brightWhite: string;
}

/** Search decorations must be #RRGGBB per addon typings - fixed neutrals. */
const SEARCH_DECORATIONS = {
  matchBackground: '#3b4261',
  matchOverviewRuler: '#6ab4f8',
  activeMatchBackground: '#a78bfa',
  activeMatchColorOverviewRuler: '#a78bfa',
} as const;

/**
 * `bellStyle: 'none'` - a terminal bell in a tabbed IDE is a distraction, not a
 * notification: it steals attention from the editor, and a long background build
 * that tabs away from you keeps going.
 *
 * The option is a 5.4 addition and `xterm` is pinned at 5.3 here, so it cannot
 * be passed through the typed constructor. It is set through a widened type
 * instead: harmless on 5.3 (unknown options are dropped), and picked up the
 * moment the dependency moves to 5.4, with no second edit.
 *
 * On 5.3 the audible part does not come from xterm at all - the BEL byte goes to
 * the WebView, whose host decides what to do with it - so the portable half is
 * `consumeBell`, which claims the `onBell` event so nothing downstream can turn
 * it into a sound. An error worth surfacing is announced by its EXIT CODE, which
 * the pane header and the tab strip already show.
 */
export const BELL_SUPPRESSION = { bellStyle: 'none' } as const;

/** The xterm surface `consumeBell` touches, narrowed so it can be faked. */
interface BellAwareTerminal {
  options?: object;
  onBell?: (listener: () => void) => { dispose: () => void } | void;
}

/**
 * Apply {@link BELL_SUPPRESSION} to a terminal and swallow its bell events.
 * Returns true when both halves took. Safe on a terminal that supports neither -
 * a build without a bell is a build with nothing to suppress.
 */
export function consumeBell(term: BellAwareTerminal): boolean {
  let applied = false;
  if (term && typeof term.options === 'object' && term.options) {
    try {
      Object.assign(term.options, BELL_SUPPRESSION);
      applied = true;
    } catch {
      // A frozen options object: the event half below is still worth taking.
    }
  }
  if (term && typeof term.onBell === 'function') {
    term.onBell(() => {});
    applied = true;
  }
  return applied;
}

function decodeBase64(str: string): string {
  try {
    const binary = atob(str);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < bytes.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    try {
      return atob(str);
    } catch {
      return str;
    }
  }
}

/** The slice of xterm's private render service this patch reaches into. */
interface RenderServicePatch {
  __patched?: boolean;
  dimensions?: unknown;
  _renderer?: { dimensions?: unknown };
}

function patchRenderService(term: Terminal) {
  try {
    const rs = (term as unknown as { _core?: { _renderService?: RenderServicePatch } })._core?._renderService;
    if (!rs || rs.__patched) return;
    rs.__patched = true;
    Object.defineProperty(rs, 'dimensions', {
      get() {
        if (this._renderer && this._renderer.dimensions) return this._renderer.dimensions;
        return { css: { cell: { width: 9, height: 17 }, canvas: { width: 800, height: 600 } }, device: { cell: { width: 9, height: 17 }, canvas: { width: 800, height: 600 } }, actualCellWidth: 9, actualCellHeight: 17, canvasWidth: 800, canvasHeight: 600 };
      },
      configurable: true,
    });
  } catch { /* ignore */ }
}

interface TerminalInstanceProps {
  tabId: string;
  /**
   * The pane is actually visible. Restored tabs start cold: no xterm and no
   * PTY until the user selects them, so a relaunch cannot resurrect ten shells
   * (or initialize a renderer at 0×0) behind the user's back.
   */
  active?: boolean;
  cwd?: string;
  shell?: string;
  projectPath?: string;
  /** `KEY=VALUE` overrides applied to the spawned shell. */
  env?: string[];
  /**
   * Recorded rows/cols for a restored terminal, so the fresh shell is opened the
   * same shape the old one had instead of the library's default 24x80.
   * Deliberately a one-shot read by the caller - the PTY is NEW either way.
   */
  geometry?: { rows: number; cols: number };
  onSessionReady?: (ptySessionId: string) => void;
  onSessionClosed?: () => void;
  /** Child shell process exited without the user closing the tab. */
  onProcessExited?: () => void;
  onCwdChange?: (cwd: string) => void;
  /** Pane size changed - feeds the persisted record. */
  onGeometryChange?: (rows: number, cols: number) => void;
  /** OSC 133 `D` mark: the last command's exit code, or null when unknown. */
  onCommandExit?: (exitCode: number | null) => void;
  /** PTY create failed - the tab is mounted but has no live shell. Called with
   *  an empty string once the PTY is up, which clears the panel's error state. */
  onError?: (message: string) => void;
  /** Bump to tear down and re-create this tab's PTY (the panel's Retry button). */
  retryNonce?: number;
}

// -- PTY lease: at most one `terminal_create` per logical terminal ------------
// A `tabId` is the identity of one logical terminal, so it may hold exactly one
// backend PTY. React 19 StrictMode runs every effect setup twice and the
// cleanup for the first setup fires while `terminalCreate` is still in flight —
// without this lease each setup spawned its own shell (two PTYs, two
// user-PTY quota slots, and after enough duplicates every further spawn was
// rejected by the 12-PTY cap so *no* terminal started).
//
// `holders` counts mounted instances waiting on / using the lease. Releasing
// the last holder kills the PTY - but only once it exists: an orphaned lease
// whose create is still pending is kept so a remount joins it instead of
// issuing a second create, and it is killed as soon as it resolves.
interface PtyLease {
  ptyId: string | null;
  promise: Promise<string>;
  holders: number;
  orphaned: boolean;
}

const ptyLeases = new Map<string, PtyLease>();

// Exported for tests only (same seam as terminalStore's `_resetGitRefreshState`).
export const _acquirePtyLease = acquirePtyLease;
export const _releasePtyLease = releasePtyLease;
/** Test-only: forget every lease without killing anything. */
export function _resetPtyLeases(): void {
  ptyLeases.clear();
}

function acquirePtyLease(tabId: string, create: () => Promise<string>): PtyLease {
  const existing = ptyLeases.get(tabId);
  if (existing) {
    existing.holders += 1;
    existing.orphaned = false;
    return existing;
  }
  const lease: PtyLease = { ptyId: null, promise: null as unknown as Promise<string>, holders: 1, orphaned: false };
  lease.promise = create().then(
    (id) => {
      lease.ptyId = id;
      // A holder that came and went while the spawn was in flight: kill now so
      // the slot is released instead of leaking until the reaper notices.
      if (lease.holders === 0) {
        ptyLeases.delete(tabId);
        terminalKill(id).catch(() => {});
      }
      return id;
    },
    (err) => {
      ptyLeases.delete(tabId);
      throw err;
    },
  );
  // Nothing may observe this rejection twice; the real consumer re-throws it.
  lease.promise.catch(() => {});
  ptyLeases.set(tabId, lease);
  return lease;
}

function releasePtyLease(tabId: string, lease: PtyLease): void {
  if (ptyLeases.get(tabId) !== lease) return; // already dropped (tab closed)
  lease.holders -= 1;
  if (lease.holders > 0) return;
  if (lease.ptyId) {
    ptyLeases.delete(tabId);
    terminalKill(lease.ptyId).catch(() => {});
  } else {
    lease.orphaned = true; // keep until the pending create resolves
  }
}

/** Force-drop a tab's lease (its tab is being closed for good). */
function dropPtyLease(tabId: string): void {
  const lease = ptyLeases.get(tabId);
  if (!lease) return;
  ptyLeases.delete(tabId);
  lease.holders = 0;
  lease.orphaned = true;
  if (lease.ptyId) terminalKill(lease.ptyId).catch(() => {});
}

/** Normalize anything thrown by a Tauri command into a human-readable line. */
export function terminalErrorMessage(err: unknown): string {
  if (err instanceof Error) return err.message || String(err);
  if (typeof err === 'string') return err;
  if (err && typeof err === 'object' && 'message' in err) {
    const m = (err as { message?: unknown }).message;
    if (typeof m === 'string' && m) return m;
  }
  return String(err);
}

/** Scrollback rows replayed into a restored pane. */
const RESTORE_ROWS = 2000;
/** localStorage is a shared ~5 MB budget, so cap the snapshot per terminal. */
const PERSIST_MAX_CHARS = 1_000_000;

// The storage keys are `sessionPersistence`'s: the restore path and the live
// pane have to agree on them or a saved buffer is written under one name and
// read under another. Declaring them twice was exactly that drift waiting to
// happen.

/** Last known backend PTY id for a tab - the backend scrollback survives a
 *  frontend-only reload, so it is the second restore source. */
export function readStoredPtyId(tabId: string): string | null {
  try { return localStorage.getItem(PTY_KEY(tabId)); } catch { return null; }
}

function storePtyId(tabId: string, id: string): void {
  try { localStorage.setItem(PTY_KEY(tabId), id); } catch { /* ignore */ }
}

/** Drop everything persisted for a tab. Call when the tab is closed for good,
 *  otherwise a reopened tab would inherit a dead pane's history. */
export function clearStoredTerminal(tabId: string): void {
  dropPtyLease(tabId);
  try {
    localStorage.removeItem(PTY_KEY(tabId));
    localStorage.removeItem(SCROLLBACK_KEY(tabId));
  } catch { /* ignore */ }
}

export function TerminalInstance({ tabId, active, cwd, shell, projectPath, env, geometry, onSessionReady, onSessionClosed, onProcessExited, onCwdChange, onGeometryChange, onCommandExit, onError, retryNonce }: TerminalInstanceProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  // Set by the PTY effect: a fit request that runs through the coalescing
  // scheduler. The activation effect lives outside that effect's scope, and
  // calling `fit()` directly from it would write layout outside the scheduler
  // the ResizeObserver path is carefully routed through.
  const requestFitRef = useRef<() => void>(() => {});
  // Lazy start: a tab that has never been selected owns no PTY and no xterm.
  // Once started it stays warm, so switching back keeps the buffer and shell.
  const [started, setStarted] = useState(active !== false);
  const [ready, setReady] = useState(false);
  // A dead shell is not "starting": without this the overlay below would claim
  // a shell is coming up forever behind the panel's Restart bar.
  const [exited, setExited] = useState(false);
  useEffect(() => {
    if (active !== false) setStarted(true);
  }, [active]);
  const searchAddonRef = useRef<SearchAddon | null>(null);
  const termRef = useRef<Terminal | null>(null);
  const fitAddonRef = useRef<FitAddon | null>(null);
  const ptyIdRef = useRef<string | null>(null);
  // Input is coalesced before it reaches the PTY. A keystroke used to be its
  // own Tauri invoke, and Tauri dispatches invokes independently: two fast
  // keystrokes could reach the shell out of order. A short buffer plus an
  // immediate flush on Enter/Ctrl-C keeps interactive latency imperceptible
  // while making ordering deterministic.
  const inputBufferRef = useRef('');
  const inputTimerRef = useRef<number | null>(null);
  const projectPathRef = useRef(projectPath);
  projectPathRef.current = projectPath;
  // Read by the focus-request listener: a warm but hidden pane must never pull
  // the keyboard away from the pane the user is actually looking at.
  const activeRef = useRef(active !== false);
  activeRef.current = active !== false;
  // `onError` / `onGeometryChange` / `onCommandExit` are fresh inline closures on
  // every parent render; refs keep them out of the PTY effect's dependency list
  // without dropping the callbacks.
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  const onGeometryChangeRef = useRef(onGeometryChange);
  onGeometryChangeRef.current = onGeometryChange;
  const onCommandExitRef = useRef(onCommandExit);
  onCommandExitRef.current = onCommandExit;
  // The PTY effect owns one xterm session for the lifetime of a tab, so nothing
  // it only *reads* may become a dependency of it. `cwd` in particular is
  // rewritten by the shell's own OSC 7 on every `cd`, `shell`/`env` change when
  // the user edits the profile, and the search handlers are re-created on every
  // keystroke in the search box - as dependencies each of those would dispose
  // the terminal and spawn a second shell. They are creation-time inputs or live
  // callbacks, so they are read through refs and the effect still runs once per
  // tab (plus once per explicit retry).
  const cwdRef = useRef(cwd);
  cwdRef.current = cwd;
  const shellRef = useRef(shell);
  shellRef.current = shell;
  const envRef = useRef(env);
  envRef.current = env;
  const onSessionReadyRef = useRef(onSessionReady);
  onSessionReadyRef.current = onSessionReady;
  const onSessionClosedRef = useRef(onSessionClosed);
  onSessionClosedRef.current = onSessionClosed;
  const onProcessExitedRef = useRef(onProcessExited);
  onProcessExitedRef.current = onProcessExited;
  const onCwdChangeRef = useRef(onCwdChange);
  onCwdChangeRef.current = onCwdChange;
  // Recorded geometry is a one-shot: it sizes the FIRST PTY this tab gets and
  // must not be re-read on a retry, or a retry would silently resize the shell.
  const initialGeometryRef = useRef(geometry);
  // The staged spawn inputs (restored geometry, task env) are one-shot reads
  // owned by the store, but they must be consumed AFTER commit, not during
  // render: React 19 StrictMode renders twice, so a render-time take() left the
  // surviving instance with the value the discarded render had already eaten.
  // The effect below reads them once and keeps its own copy for retries.
  const stagedSpawnRef = useRef<{ env?: string[]; geometry?: RestoredGeometry } | null>(null);
  const [searchQuery, setSearchQuery] = useState('');
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [regexMode, setRegexMode] = useState(false);
  // n/m match counter from SearchAddon.onDidChangeResults
  const [matchInfo, setMatchInfo] = useState<{ index: number; count: number } | null>(null);
  // `null` = the query has not been searched yet; `false` = searched, zero hits.
  const [searchFound, setSearchFound] = useState<boolean | null>(null);
  const searchInputRef = useRef<HTMLInputElement>(null);

  const isSearchVisible = useStore((s) => s.terminalSearch.visible);
  const setTerminalSearch = useStore((s) => s.setTerminalSearch);

  const searchOpts = useCallback((): { regex: boolean; caseSensitive: boolean; wholeWord: boolean; decorations: typeof SEARCH_DECORATIONS } => {
    return { regex: regexMode, caseSensitive, wholeWord: false, decorations: SEARCH_DECORATIONS };
  }, [regexMode, caseSensitive]);

  const flushTerminalInput = useCallback(() => {
    if (inputTimerRef.current !== null) {
      window.clearTimeout(inputTimerRef.current);
      inputTimerRef.current = null;
    }
    const data = inputBufferRef.current;
    inputBufferRef.current = '';
    const pty = ptyIdRef.current;
    if (!data || !pty) return;
    terminalWrite(pty, data).catch(() => { /* the pane already reports a dead PTY */ });
  }, []);

  const queueTerminalInput = useCallback((data: string) => {
    if (!data) return;
    inputBufferRef.current += data;
    // Enter and Ctrl-C are the two bytes where a few milliseconds of batching
    // would be felt as lag. Everything else rides the 8ms window.
    if (data.includes('\r') || data.includes('\n') || data.includes('\x03')) {
      flushTerminalInput();
      return;
    }
    if (inputTimerRef.current === null) {
      inputTimerRef.current = window.setTimeout(flushTerminalInput, 8);
    }
  }, [flushTerminalInput]);

  const handleSearch = useCallback((query: string) => {
    setSearchQuery(query);
    setMatchInfo(null);
    setSearchFound(query ? false : null);
    if (searchAddonRef.current) {
      if (query) {
        const opts = searchOpts();
        const result = searchAddonRef.current.findNext(query, opts);
        if (!result) {
          searchAddonRef.current.findPrevious(query, opts);
        }
      } else {
        searchAddonRef.current.clearDecorations();
      }
    }
  }, [searchOpts]);

  const handleSearchNext = useCallback(() => {
    if (searchQuery && searchAddonRef.current) {
      searchAddonRef.current.findNext(searchQuery, searchOpts());
    }
  }, [searchQuery, searchOpts]);

  const handleSearchPrev = useCallback(() => {
    if (searchQuery && searchAddonRef.current) {
      searchAddonRef.current.findPrevious(searchQuery, searchOpts());
    }
  }, [searchQuery, searchOpts]);

  // Same reason as the callbacks above: the PTY effect must not re-run for a
  // search keystroke, but the chord it binds has to act on the query and the
  // match options as they are now, not as they were when the tab mounted.
  const handleSearchNextRef = useRef(handleSearchNext);
  handleSearchNextRef.current = handleSearchNext;
  const handleSearchPrevRef = useRef(handleSearchPrev);
  handleSearchPrevRef.current = handleSearchPrev;

  useEffect(() => {
    if (!started) return;
    const el = containerRef.current;
    if (!el) return;
    setReady(false);
    setExited(false);
    let disposed = false;
    let term: Terminal | null = null;
    let fitAddon: FitAddon | null = null;
    let searchAddon: SearchAddon | null = null;
    let serializeAddon: SerializeAddon | null = null;
    let webglAddon: WebglAddon | null = null;
    let webLinksAddon: WebLinksAddon | null = null;
    let links: InstalledTerminalLinks | null = null;
    let ro: ResizeObserver | null = null;
    let handleBeforeUnload: (() => void) | null = null;
    let sessionId: string | null = null;
    let lease: PtyLease | null = null;
    let leaseReleased = false;
    const releaseLease = () => {
      if (leaseReleased) return;
      leaseReleased = true;
      if (lease) releasePtyLease(tabId, lease);
    };
    let unlistenOutput: (() => void) | null = null;
    let unlistenCwd: (() => void) | null = null;
    let unlistenClear: (() => void) | null = null;
    let unlistenExited: (() => void) | null = null;
    // Holds back a sequence that straddled two reads; the text is never changed.
    const parser = createShellIntegrationParser();
    // Reads one buffer line by its absolute index, for the `OSC 133;C;<n>` mark
    // that names the line the command ended on.
    const readBufferLine = (line: number): unknown => {
      try {
        return term?.buffer.active.getLine(line)?.translateToString(true) ?? null;
      } catch {
        return null;
      }
    };
    const runningCommand = createRunningCommandModel(readBufferLine);

    // PTY reflow is the shell's cue to redraw the prompt. Fitting on every
    // ResizeObserver tick while a panel is being dragged makes the prompt jump
    // to a new line on each intermediate width; coalesce the PTY resize so the
    // shell sees one settled geometry, while xterm still fits immediately.
    let ptyResizeTimer: ReturnType<typeof setTimeout> | null = null;
    const schedulePtyResize = (sid: string | null, rows: number, cols: number, delay = 120) => {
      if (!sid) return;
      if (ptyResizeTimer) clearTimeout(ptyResizeTimer);
      ptyResizeTimer = setTimeout(() => {
        ptyResizeTimer = null;
        terminalResize(sid, rows, cols).catch(() => {});
      }, delay);
    };

    const handleFit = () => {
      if (disposed || !fitAddon || !term) return;
      // A hidden pane (inactive tab, collapsed dock, unopened centre view) has
      // zero client size. Fitting there produces 0-row/0-col PTYs and blank
      // WebGL surfaces, so the geometry is only ever changed while visible.
      if (!canFitTerminal(containerRef.current)) return;
      try {
        const previousRows = term.rows;
        const previousCols = term.cols;
        fitAddon.fit();
        // fit() writes layout. Only tell the PTY (and the persisted record)
        // when the geometry actually changed, so a no-op fit cannot echo back
        // through the observer as a new size.
        if (term.rows === previousRows && term.cols === previousCols) return;
        if (sessionId) schedulePtyResize(sessionId, term.rows, term.cols);
        onGeometryChangeRef.current?.(term.rows, term.cols);
      } catch { /* ignore */ }
    };
    // Observer callbacks only record the box; the fit (a layout write) runs in
    // the next animation frame. See `resizeScheduler.ts` for why.
    const fitScheduler = createFitScheduler(handleFit);
    // One entry point for every fit that is not the observer's own delivery:
    // the panel's explicit `haru-terminal-layout` and the activation effect.
    const requestFit = () => {
      const host = containerRef.current;
      if (!host) return;
      fitScheduler.schedule(host.clientWidth, host.clientHeight);
    };
    requestFitRef.current = requestFit;
    window.addEventListener('haru-terminal-layout', requestFit);

    const raf = requestAnimationFrame(() => {
      if (disposed) return;

      term = new Terminal({
        cursorBlink: true,
        // `installUnicodeWidth` uses the proposed unicode API; without this
        // xterm throws during construction and the pane stays on "Starting
        // shell…" forever. The API is stable enough for the width hook and the
        // failure mode (no terminal at all) is worse than the opt-in.
        allowProposedApi: true,
        cursorStyle: useStore.getState().terminalSettings.cursor_style || 'bar',
        cursorWidth: 2,
        letterSpacing: 0.5,
        scrollback: useStore.getState().terminalSettings.scrollback_lines || 10000,
        scrollOnUserInput: true,
        smoothScrollDuration: 100,
        fontSize: useStore.getState().terminalSettings.font_size || 14,
        fontFamily: useStore.getState().terminalSettings.font_family || FONTS.mono,
        // Deliberately opaque. The WebGL renderer ignores `allowTransparency`;
        // leaving it true made xterm's viewport fall back to its black default
        // instead of the active theme's terminal surface.
        allowTransparency: false,
        // Silenced: see `BELL_SUPPRESSION`. Applied through the widened type
        // because `xterm` 5.3's constructor typings predate the option.
        ...(BELL_SUPPRESSION as unknown as Record<string, unknown>),
        theme: buildXtermTheme(),
      });
      // The portable half of the same promise - see `consumeBell`.
      consumeBell(term);
      // CJK, emoji and combining marks measured as their real cell width, so
      // columns stay aligned. Best effort: a build without the hook keeps
      // xterm's (narrow) default rather than failing the pane.
      installUnicodeWidth(term);

      fitAddon = new FitAddon();
      searchAddon = new SearchAddon();
      searchAddonRef.current = searchAddon;
      termRef.current = term;
      fitAddonRef.current = fitAddon;
      term.loadAddon(fitAddon);
      term.loadAddon(searchAddon);
      // Serializes the live buffer so the pane can be replayed after a reload.
      serializeAddon = new SerializeAddon();
      try {
        term.loadAddon(serializeAddon);
      } catch { /* non-fatal: restore falls back to backend scrollback */ }
      // Links. The web-links addon's default handler is `window.open()`, which in
      // a Tauri webview opens a stray browser window outside the app - so it is
      // handed an explicit handler that goes to the OS browser instead.
      try {
        webLinksAddon = new WebLinksAddon(createWebLinkHandler());
        term.loadAddon(webLinksAddon);
      } catch { /* non-fatal: URLs stay inert, paths still work below */ }
      // WebGL only for a pane that is actually on screen. Loading it into a
      // zero-sized/hidden host can leave a permanently blank canvas; hidden
      // tabs now stay cold anyway (see `started`), and this guard covers a
      // dock that is still laying out.
      try {
        if (canFitTerminal(el)) {
          webglAddon = new WebglAddon();
          webglAddon.onContextLoss(() => {
            // Dispose, not reload: xterm falls back to the DOM renderer, which
            // is slower but always paints.
            webglAddon?.dispose();
          });
          term.loadAddon(webglAddon);
        }
      } catch {
        // WebGL unavailable — the default canvas renderer is used instead.
      }
      term.open(el);
      patchRenderService(term);

      // `file:line:col` links (cargo, tsc, rg, the agent's own paths) open in
      // the editor, and the same install takes over OSC 8 hyperlinks - which
      // xterm otherwise answers with `confirm()` + `window.open()`. After
      // `open` so the modifier-key watch has a real element to listen on.
      try {
        links = installTerminalLinks(term);
      } catch { /* non-fatal: the pane is still fully usable */ }

      handleFit();

      ro = new ResizeObserver((entries) => {
        // Only the latest entry matters; earlier ones are already superseded.
        // Reading `contentRect` (already measured) avoids a layout read inside
        // the observer callback, and the scheduler ignores zero/unchanged
        // boxes before it ever schedules a write.
        const box = entries[entries.length - 1]?.contentRect;
        fitScheduler.schedule(box?.width ?? 0, box?.height ?? 0);
      });
      ro.observe(el);
      // The host is 100% of its parent, so the host's own box already tracks a
      // panel resize. Observing the parent too only duplicated every entry.

      // Match counter: fires only while decorations are enabled (we always
      // pass them). resultIndex is -1 when the highlight cap is exceeded.
      try {
        searchAddon.onDidChangeResults((r) => {
          if (disposed) return;
          if (!r || r.resultCount === 0) { setMatchInfo(null); setSearchFound(false); return; }
          setMatchInfo({ index: r.resultIndex, count: r.resultCount });
          setSearchFound(true);
        });
      } catch { /* older addon builds */ }

      // Ctrl+Shift+C / Ctrl+Shift+V + copy-on-select support.
      try {
        term.attachCustomKeyEventHandler((ev) => {
          if (ev.type !== 'keydown') return true;
          const key = ev.key.toLowerCase();
          if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && key === 'c') {
            const sel = term?.hasSelection() ? term.getSelection() : '';
            if (sel) {
              navigator.clipboard.writeText(sel).catch(() => {});
              return false;
            }
            // No selection: fall through so the shell still receives ^C.
            return true;
          }
          if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && key === 'v') {
            navigator.clipboard.readText().then((text) => {
              if (text && term) term.paste(text);
            }).catch(() => {});
            return false;
          }
          return true;
        });
      } catch { /* ignore */ }

      // Copy-on-select reads the setting live so toggling applies instantly.
      try {
        term.onSelectionChange(() => {
          if (disposed || !term) return;
          const settings = useStore.getState().terminalSettings;
          if (!settings.copy_on_select) return;
          const sel = term.hasSelection() ? term.getSelection() : '';
          if (sel) navigator.clipboard.writeText(sel).catch(() => {});
        });
      } catch { /* ignore */ }

      const persistScrollback = () => {
        if (!serializeAddon) return;
        try {
          let data = serializeAddon.serialize({ scrollback: RESTORE_ROWS });
          if (data.length > PERSIST_MAX_CHARS) data = data.slice(-PERSIST_MAX_CHARS);
          if (data) localStorage.setItem(SCROLLBACK_KEY(tabId), data);
        } catch { /* serialize/quota failure - skip the snapshot */ }
      };
      // beforeunload is the only hook that reliably runs when the webview is
      // torn down, which is exactly when the buffer would otherwise be lost.
      // Deliberately NOT on unmount: a close unmount would re-persist a tab
      // that is being deleted (and the terminal shell is killed either way).
      handleBeforeUnload = () => persistScrollback();
      window.addEventListener('beforeunload', handleBeforeUnload);

      const restoreScrollback = async (joiningExistingLease: boolean): Promise<void> => {
        // 1. Snapshot taken by the previous instance of this tab (has colors).
        let restored = false;
        try {
          const blob = localStorage.getItem(SCROLLBACK_KEY(tabId));
          if (blob) {
            localStorage.removeItem(SCROLLBACK_KEY(tabId));
            term?.write(blob);
            restored = true;
          }
        } catch { /* ignore */ }
        if (restored) return;

        // 2. Backend scrollback - still alive after a frontend-only reload
        //    because the Rust process and its PTY survive it.
        //    Skipped when this instance merely JOINED a live lease: that PTY is
        //    this tab's own live shell and killing it would strand the lease.
        if (joiningExistingLease) return;
        const previousPty = readStoredPtyId(tabId);
        if (!previousPty) return;
        try {
          const lines = await terminalGetLines(previousPty, 0, RESTORE_ROWS);
          if (lines.length) term?.write(lines.join('\r\n') + '\r\n');
          // Nothing can type into the old shell any more, and its user-PTY
          // slot would stay taken until the app exits.
          terminalKill(previousPty).catch(() => {});
        } catch { /* session already gone */ }
      };

      /**
       * Subscribe to one PTY's events. Deliberately a separate step that runs
       * BEFORE `terminal_create`: Tauri events are fire-and-forget, and the
       * backend's reader thread starts emitting as soon as the shell spawns.
       * Subscribing second is how the initial prompt used to disappear.
       */
      const attachListeners = async (ptyId: string) => {
        unlistenOutput = await listen<string>(`terminal:output:${ptyId}`, (ev) => {
          if (disposed) return;
          let text: string;
          try {
            text = decodeBase64(ev.payload);
          } catch {
            text = ev.payload;
          }
          const events = parser.feed(text);
          // Never modified: xterm gets the same string, marks and all.
          term?.write(text);
          // Applied AFTER the write: an `OSC 133;C;<n>` mark names a buffer
          // line, and that line is only complete once the bytes carrying it
          // have been rendered. Reading it before the write would report the
          // previous command's text.
          for (const event of events) {
            if (event.type === 'done') onCommandExitRef.current?.(event.exitCode);
            setRunningCommand(tabId, runningCommand.apply(event));
          }
        });

        unlistenCwd = await listen<string>(`pty-cwd-${ptyId}`, (ev) => {
          if (!disposed && ev.payload) {
            const root = projectPathRef.current;
            if (root) {
              const p = ev.payload.replace(/\\/g, '/');
              const r = root.replace(/\\/g, '/').replace(/\/$/, '');
              if (p !== r && !p.startsWith(r + '/')) return;
            }
            onCwdChangeRef.current?.(ev.payload);
            useStore.getState().setCurrentDir(ev.payload);
          }
        });

        unlistenClear = await listen<string>(`haru:clear-terminal`, (ev) => {
          if (!disposed && ev.payload === tabId && term) {
            term.clear();
          }
        });

        // Backend reap loop announces dead shells best-effort. Registered
        // before the spawn so a shell that dies immediately is not missed.
        unlistenExited = await listen<string>(`terminal-exited:${ptyId}`, () => {
          if (disposed) return;
          setReady(false);
          setExited(true);
          onProcessExitedRef.current?.();
        });
      };

      const init = async () => {
        try {
          handleFit();
          // Consume the store's one-shot spawn inputs here (after commit), not
          // during render. Reused for a retry so a retried shell keeps the
          // environment the first attempt was given.
          const staged = stagedSpawnRef.current ?? (stagedSpawnRef.current = {
            env: envRef.current ?? takeTerminalEnv(tabId),
            geometry: initialGeometryRef.current ?? takeRestoredGeometry(tabId) ?? undefined,
          });
          // A restored terminal is sized from its record so the fresh shell has
          // the old one's shape. Not a claim that the old process survived —
          // only that the window you get back looks the same.
          const recorded = staged.geometry;
          const initialRows = recorded?.rows && recorded.rows > 0
            ? recorded.rows
            : (term?.rows && term.rows > 0 ? term.rows : 24);
          const initialCols = recorded?.cols && recorded.cols > 0
            ? recorded.cols
            : (term?.cols && term.cols > 0 ? term.cols : 80);

          // One terminalCreate per tabId, ever: a duplicated effect setup joins
          // the existing lease instead of spawning a second shell.
          const joiningExistingLease = ptyLeases.has(tabId);
          if (!joiningExistingLease) {
            // Replay history while no live shell exists, so restored scrollback
            // can never interleave with fresh prompt output.
            await restoreScrollback(false);
          }
          if (disposed) return;

          const ptyId = newPtyId();
          const held = acquirePtyLease(tabId, () => attachThenCreate(
            ptyId,
            // Listener first, spawn second. This is the whole fix for the
            // blank-pane race: no byte can be emitted before we are listening.
            attachListeners,
            (id) => terminalCreate(
              id,
              initialRows,
              initialCols,
              shellRef.current,
              cwdRef.current || undefined,
              staged.env,
            ),
            () => disposed,
          ));
          lease = held;

          if (disposed) { releaseLease(); return; }

          const created = await held.promise;
          if (disposed) return; // the lease releases the PTY for us

          // A setup that joined a lease did not own the listeners that were
          // registered for the spawn; attach its own now.
          if (joiningExistingLease) await attachListeners(created);
          if (disposed) return;

          sessionId = created;
          ptyIdRef.current = created;
          storePtyId(tabId, created);

          term!.onData((data) => {
            // The PTY id lives in a ref: an adopted/restored session can
            // replace it without re-running the terminal effect, and the
            // buffer must always flush to the current process.
            queueTerminalInput(data);
          });

          onSessionReadyRef.current?.(created);
          onErrorRef.current?.('');
          setExited(false);
          setReady(true);

          // Shell integration is deliberately not installed in the agent
          // terminal. On PowerShell the multi-line prompt wrapper is echoed
          // into the PTY and leaves the first screen in a continuation state;
          // a clean prompt matters more than opt-in exit-code marks. The
          // harness command log is independent of OSC 133.

          setTimeout(() => {
            if (disposed || !term) return;
            requestFit();
            term.focus();
          }, 100);

        } catch (err) {
          // Surface PTY failures (e.g. the backend's 12-PTY user cap) as a
          // toast AND as inline panel state - a terminal that never started
          // used to be completely silent.
          setReady(false);
          setExited(true);
          const message = `Terminal failed to start: ${terminalErrorMessage(err)}`;
          console.error('[Terminal] init:', err);
          onErrorRef.current?.(message);
          try { useStore.getState().addNotification(message, 'error'); } catch { /* standalone */ }
        }
      };
      init();
    });

    // Keyboard shortcuts for search. Every mounted tab instance listens, and
    // AppShell binds Ctrl+F to toggleFileTree - so only claim the chord when
    // this terminal (or its search bar) actually owns the keyboard.
    const ownsKeyboard = () => {
      // A hidden pane (inactive tab, collapsed dock, or the mounted-but-hidden
      // surface) must not claim the chord even if focus was left inside it.
      if (!activeRef.current) return false;
      const el = containerRef.current;
      if (el && el.contains(document.activeElement)) return true;
      return document.activeElement === searchInputRef.current;
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (!ownsKeyboard()) return;
      if ((e.ctrlKey || e.metaKey) && e.key === 'f') {
        e.preventDefault();
        // Read live: this effect only re-runs per tab, so the captured
        // `isSearchVisible` would be frozen at mount time.
        const visible = useStore.getState().terminalSearch.visible;
        setTerminalSearch({ visible: !visible });
        if (!visible) {
          setTimeout(() => searchInputRef.current?.focus(), 50);
        }
      }
      if ((e.ctrlKey || e.metaKey) && e.key === 'g') {
        e.preventDefault();
        handleSearchNextRef.current();
      }
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key === 'G') {
        e.preventDefault();
        handleSearchPrevRef.current();
      }
    };
    window.addEventListener('keydown', handleKeyDown);

    // The panel owns tab activation, but only this instance owns the xterm
    // textarea. A tab click used to leave focus on <body>, so typing after a
    // tab switch produced no PTY writes at all - it looked like a dead shell.
    const handleFocusRequest = (e: Event) => {
      const id = (e as CustomEvent<string>).detail;
      if (id === tabId && activeRef.current && termRef.current) {
        try { termRef.current.focus(); } catch { /* pane is being torn down */ }
      }
    };
    window.addEventListener('haru:focus-terminal', handleFocusRequest);

    return () => {
      disposed = true;
      // Flush the last partial keystroke before the lease releases the PTY.
      flushTerminalInput();
      if (inputTimerRef.current !== null) {
        window.clearTimeout(inputTimerRef.current);
        inputTimerRef.current = null;
      }
      window.removeEventListener('haru-terminal-layout', requestFit);
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('haru:focus-terminal', handleFocusRequest);
      if (handleBeforeUnload) window.removeEventListener('beforeunload', handleBeforeUnload);
      cancelAnimationFrame(raf);
      if (ptyResizeTimer) {
        clearTimeout(ptyResizeTimer);
        ptyResizeTimer = null;
      }
      if (ro) ro.disconnect();
      fitScheduler.cancel();
      requestFitRef.current = () => {};
      if (unlistenOutput) unlistenOutput();
      if (unlistenCwd) unlistenCwd();
      if (unlistenClear) unlistenClear();
      if (unlistenExited) unlistenExited();
      searchAddonRef.current = null;
      termRef.current = null;
      fitAddonRef.current = null;
      ptyIdRef.current = null;
      // The lease owns the PTY's lifetime: the kill happens only once the last
      // holder lets go, and a create still in flight is killed the moment it
      // resolves. A direct `terminalKill` here would double-release the
      // backend user-PTY quota slot.
      releaseLease();
      if (webglAddon) {
        try { webglAddon.dispose(); } catch { /* ignore */ }
      }
      // Both link halves first: the OSC 8 handler is a terminal option, so it
      // has to be handed back before the terminal itself goes away.
      if (links) {
        try { links.dispose(); } catch { /* ignore */ }
      }
      if (webLinksAddon) {
        try { webLinksAddon.dispose(); } catch { /* ignore */ }
      }
      if (serializeAddon) {
        try { serializeAddon.dispose(); } catch { /* ignore */ }
      }
      if (term) {
        try { term.dispose(); } catch { /* ignore */ }
      }
      // The pane is gone, so whatever it was running is not running anywhere -
      // leaving it in the registry would label a dead tab.
      setRunningCommand(tabId, null);
      onSessionClosedRef.current?.();
    };
  }, [tabId, started, retryNonce, setTerminalSearch, flushTerminalInput, queueTerminalInput]);

  // A warm tab that was hidden (`display:none`) while another tab was active
  // has no valid geometry. Refit on the frame it becomes visible again; xterm
  // cannot observe size changes on a display:none host by itself. The request
  // goes through the same coalescing scheduler as every other fit - a direct
  // `fit()` here would write layout outside it and could re-enter the observer.
  useEffect(() => {
    if (active === false || !started) return;
    const raf = requestAnimationFrame(() => requestFitRef.current());
    return () => cancelAnimationFrame(raf);
  }, [active, started]);

  // -- Live theme / font / cursor updates (debounced 150ms) ------------------
  // Theme tokens are CSS variables, so any of these store fields changing
  // means the document styles were rewritten and vars need a re-read. Each
  // field is selected on its own and the signature is memoized: stringifying
  // the custom theme inside a store selector re-ran on every unrelated store
  // update.
  const themeId = useStore((s) => s.theme);
  const themeMode = useStore((s) => s.themeMode);
  const darkThemeId = useStore((s) => s.darkThemeId);
  const lightThemeId = useStore((s) => s.lightThemeId);
  const customDarkTheme = useStore((s) => s.customDarkTheme);
  const customLightTheme = useStore((s) => s.customLightTheme);
  const themeSignature = useMemo(
    () =>
      `${themeId}|${themeMode}|${darkThemeId}|${lightThemeId}` +
      `|${customDarkTheme ? JSON.stringify(customDarkTheme) : ''}` +
      `|${customLightTheme ? JSON.stringify(customLightTheme) : ''}`,
    [themeId, themeMode, darkThemeId, lightThemeId, customDarkTheme, customLightTheme],
  );
  const terminalSettings = useStore((s) => s.terminalSettings);
  useEffect(() => {
    const timer = setTimeout(() => {
      const t = termRef.current;
      if (!t) return;
      t.options.theme = buildXtermTheme();
      t.options.fontSize = terminalSettings.font_size || 14;
      t.options.fontFamily = terminalSettings.font_family || FONTS.mono;
      t.options.cursorStyle = terminalSettings.cursor_style || 'bar';
      t.options.scrollback = terminalSettings.scrollback_lines || 10000;
      // Theme changes recolor the existing buffer; without a refresh the
      // renderer can keep the previous surface until the next write.
      try { t.refresh(0, Math.max(1, t.rows) - 1); } catch { /* ignore */ }
      // Same scheduler as every other fit: a direct `fit()` here was the last
      // layout write that could re-enter the ResizeObserver. The PTY resize is
      // part of the fit (it only fires when the geometry actually changed).
      requestFitRef.current();
    }, 150);
    return () => clearTimeout(timer);
  }, [themeSignature, terminalSettings]);

  // Opening search from the toolbar (or the palette) must put the caret in the
  // field; otherwise the bar appears but the next keystroke goes to the shell.
  useEffect(() => {
    if (!isSearchVisible || active === false) return;
    const timer = window.setTimeout(() => {
      searchInputRef.current?.focus();
      searchInputRef.current?.select();
    }, 30);
    return () => window.clearTimeout(timer);
  }, [isSearchVisible, active]);

  const counterLabel = !searchQuery
    ? ''
    : searchFound === false
      ? 'No results'
      : matchInfo
        ? `${matchInfo.index >= 0 ? matchInfo.index + 1 : '?'}/${matchInfo.count}`
        : '…';

  return (
    <div className="terminal-instance">
      {/* Search bar. Only the visible pane renders it: the store flag is global,
          so every warm tab would otherwise mount a hidden duplicate field. */}
      {isSearchVisible && active !== false && (
        <div className="terminal-search" role="search">
          <input
            ref={searchInputRef}
            type="text"
            className="terminal-search-input"
            placeholder="Find in terminal…"
            aria-label="Find in terminal"
            value={searchQuery}
            onChange={(e) => handleSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                if (e.shiftKey) handleSearchPrev(); else handleSearchNext();
              }
              if (e.key === 'Escape') {
                setTerminalSearch({ visible: false, query: '' });
                setSearchQuery('');
                setMatchInfo(null);
                setSearchFound(null);
                termRef.current?.focus();
              }
            }}
          />
          <span className="terminal-search-count" title="Matches" aria-live="polite">
            {counterLabel}
          </span>
          <button
            type="button"
            className="terminal-search-btn"
            data-on={caseSensitive || undefined}
            onClick={() => setCaseSensitive((v) => !v)}
            title="Match case"
            aria-pressed={caseSensitive}
          >Aa</button>
          <button
            type="button"
            className="terminal-search-btn"
            data-on={regexMode || undefined}
            onClick={() => setRegexMode((v) => !v)}
            title="Use regular expression"
            aria-pressed={regexMode}
          >.*</button>
          <button
            type="button"
            className="terminal-search-btn"
            onClick={handleSearchPrev}
            title="Previous (Shift+Enter)"
            aria-label="Previous match"
          >&#x25B2;</button>
          <button
            type="button"
            className="terminal-search-btn"
            onClick={handleSearchNext}
            title="Next (Enter)"
            aria-label="Next match"
          >&#x25BC;</button>
          <button
            type="button"
            className="terminal-search-btn terminal-search-close"
            onClick={() => {
              searchAddonRef.current?.clearDecorations();
              setTerminalSearch({ visible: false, query: '' });
              setSearchQuery('');
              setMatchInfo(null);
              setSearchFound(null);
              termRef.current?.focus();
            }}
            title="Close (Esc)"
            aria-label="Close search"
          >&#x2715;</button>
        </div>
      )}
      {/* Terminal container + the honest "not ready yet" state. The overlay is
          pointer-transparent so it can never eat focus from the xterm textarea. */}
      <div className="terminal-instance-body">
        <div ref={containerRef} className="terminal-instance-host" />
        {started && !ready && !exited && (
          <div className="terminal-starting" aria-live="polite">
            <Loader variant="dots" size={3} gap={3} style={{ color: 'var(--text-dim)' }} />
            Starting shell…
          </div>
        )}
      </div>
    </div>
  );
}
