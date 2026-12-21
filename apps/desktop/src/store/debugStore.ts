// Debug store - DAP session state + breakpoints for the HARU debugger UI.
//
// Standalone zustand store (NOT part of the shared haru-storage slices) with
// its own persistence key `haru-debug-storage`. ONLY breakpoints are
// persisted; everything else (session, console scrollback, variable cache,
// watches) is ephemeral and resets on reload - a debug session is meaningless
// across app restarts.
//
// Line-base contract (see lib/api/dap.ts): breakpoint lines AND stack-frame
// lines are 0-based here; convert +1 at the Monaco/event boundary.
//
// The logic that CAN be pure lives in `lib/dap/*` and is unit-tested there:
// watch reduction (`watch.ts`), inline-value line mapping (`inlineValues.ts`),
// REPL request shaping (`repl.ts`), launch.json IO (`launchConfig.ts`) and the
// "backend has no such command" fallback (`capabilities.ts`). This file is the
// wiring only.
import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import {
  dapContinue,
  dapDisconnect,
  dapEvaluateRaw,
  dapLaunch,
  dapPause,
  dapScopes,
  dapSetBreakpoints,
  dapSetExpression,
  dapRestart,
  dapStepIn,
  dapStepOut,
  dapStepOver,
  dapVariables,
  type DapEvaluateResult,
  type DapEventPayload,
  type DapFrame,
  type DapLaunchConfig,
  type DapScope,
  type DapThread,
  type DapVariable,
} from '../lib/api/dap';
import {
  isDapMethodUnsupported,
  isDapUnsupportedError,
  unsupportedDapMethods,
  withDapFallback,
  type DapUnsupportedFeature,
} from '../lib/dap/capabilities';
import {
  addWatch as reduceAddWatch,
  applyWatchEvaluations,
  editWatch as reduceEditWatch,
  markWatchesUnavailable,
  moveWatch as reduceMoveWatch,
  removeWatch as reduceRemoveWatch,
  type DebugWatchRow,
  type WatchEvaluation,
} from '../lib/dap/watch';
import {
  buildReplRequest,
  buildWatchRequest,
  REPL_RESULT_CAP,
  truncateReplResult,
  type DapEvaluateContext,
} from '../lib/dap/repl';
import {
  findInlineValue,
  mapInlineValues,
  sameFrame,
  type DapInlineValue,
  type InlineCandidate,
  type InlineValueRange,
} from '../lib/dap/inlineValues';
import {
  launchJsonPath,
  launchRelativeFor,
  readLaunchConfigFile,
  writeLaunchConfigFile,
  type LaunchConfigFile,
  type LaunchFileSystem,
  type LaunchWriteResult,
} from '../lib/dap/launchConfig';
import {
  resolveLaunchConfig,
  type LaunchVariableContext,
} from '../lib/dap/variables';

export type { DebugWatchRow } from '../lib/dap/watch';
export type { DapInlineValue, InlineValueRange } from '../lib/dap/inlineValues';

export interface BreakpointEntry {
  line: number; // 0-based
  enabled: boolean;
}

export interface DebugConsoleEntry {
  kind: 'out' | 'err' | 'repl' | 'info';
  text: string;
  time: number;
}

export type DebugStatus = 'starting' | 'running' | 'paused' | 'terminated' | 'error';

export interface DebugSessionState {
  id: string;
  adapterType: string;
  program: string;
  status: DebugStatus;
  error?: string | null;
  threads: DapThread[];
  frames: DapFrame[]; // active thread's stack (0-based lines)
  activeThreadId: number | null;
  frameId: number | null;
  scopes: DapScope[];
  /**
   * The configuration this session was launched with, remembered so Restart
   * can re-launch it. The DAP `restart` request is not available on this
   * backend (see lib/dap/capabilities.ts), so this is what makes restart
   * work at all.
   */
  launchConfig: DapLaunchConfig | null;
  /** True while a restart is in flight, so the UI can disable the button. */
  restarting: boolean;
}

export interface DebugState {
  /** Normalized forward-slash absolute path -> entries sorted by 0-based line. */
  breakpoints: Record<string, BreakpointEntry[]>;
  session: DebugSessionState | null;
  console: DebugConsoleEntry[]; // capped at CONSOLE_CAP
  variablesCache: Record<number, DapVariable[]>;
  /** Watch rows for the ACTIVE session. Mirror of `watchesBySession[session.id]`. */
  watches: DebugWatchRow[];
  /**
   * Per-session watch slices keyed by DAP session id. Watches are an artefact
   * of one paused frame, so they must not bleed into the next session - but
   * they must also not be lost when the user restarts, which is exactly the
   * case a single flat array got wrong.
   */
  watchesBySession: Record<string, DebugWatchRow[]>;
  /** Inline values for the last requested visible line range. */
  inlineValues: DapInlineValue[];
  /** The line range `inlineValues` was computed for, for cheap revalidation. */
  inlineRange: InlineValueRange | null;
  /** DAP methods the backend turned out not to have. UI greys these out. */
  unsupported: DapUnsupportedFeature[];
  /** The project's launch.json (or the default that would be created). */
  launchConfigFile: LaunchConfigFile | null;
  /** Message from the last launch.json write attempt, refusal included. */
  launchConfigWrite: LaunchWriteResult | null;
  /**
   * What `${workspaceFolder}` / `${file}` / `${env:…}` expand to. Every launch
   * goes through `resolveLaunchConfig`, so a configuration that spells its
   * paths the way a committed launch.json does reaches the adapter with real
   * paths instead of literal tokens (the backend forwards the config verbatim -
   * see `lib/dap/variables.ts`).
   */
  launchContext: LaunchVariableContext | null;

  // Breakpoint actions
  toggleBreakpoint(path: string, line: number): void;
  setBreakpoints(path: string, lines: number[]): void;
  setBreakpointEnabled(path: string, line: number, enabled: boolean): void;
  clearBreakpointsFor(path: string): void;
  clearAllBreakpoints(): void;

  // Session actions
  launch(config: DapLaunchConfig): Promise<boolean>;
  disconnect(terminate?: boolean): Promise<void>;
  /** Toolbar "stop": terminate the debuggee. */
  stop(): Promise<void>;
  /** "Detach": ask the adapter to leave the debuggee running. */
  detach(): Promise<void>;
  /**
   * DAP `restart`, with a relaunch fallback. Resolves true when a new session
   * is running, false when it could not be started.
   */
  restart(): Promise<boolean>;
  continueRun(): Promise<void>;
  pause(): Promise<void>;
  stepOver(): Promise<void>;
  stepIn(): Promise<void>;
  stepOut(): Promise<void>;

  /** Central reducer for `dap-event` payloads. */
  onDapEvent(payload: DapEventPayload): void;

  evaluate(
    expression: string,
    context?: DapEvaluateContext,
  ): Promise<DapEvaluateResult | null>;
  loadVariables(variablesReference: number): Promise<DapVariable[]>;
  refreshContext(): Promise<void>;

  // Watch actions
  addWatch(expression: string): void;
  removeWatch(id: string): void;
  /** Commit an edited expression; keeps the row identity, drops the stale result. */
  editWatch(id: string, expression: string): 'ok' | 'empty' | 'not-found';
  moveWatch(from: number, to: number): void;
  evalWatches(): Promise<void>;
  /**
   * DAP `setExpression` on a watch. Rejects with a `DapUnsupportedError` when
   * the backend has no `setExpression`; the row keeps its old value.
   */
  setWatchValue(id: string, value: string): Promise<boolean>;

  // Inline value actions
  /**
   * Map the current frame's variables onto the visible lines. `lines` is the
   * document split by line (index === 0-based line number). Returns [] and
   * leaves the previous values in place when there is no paused frame.
   */
  getInlineValues(range: InlineValueRange, lines: string[]): Promise<DapInlineValue[]>;
  clearInlineValues(): void;
  /**
   * Edit an inline value in place. DAP `setExpression`; degrades to a console
   * error and returns false when the backend has no `setExpression`.
   */
  setInlineValue(line: number, name: string, value: string): Promise<boolean>;

  // Launch configuration actions
  loadLaunchConfig(projectRoot: string, program?: string): Promise<LaunchConfigFile | null>;
  saveLaunchConfig(
    projectRoot: string,
    config: DapLaunchConfig,
    options?: { force?: boolean },
  ): Promise<LaunchWriteResult>;
  /**
   * Record what `${...}` tokens expand to. `launch` applies it to whatever it is
   * handed, so this is the single place a caller has to keep up to date - not
   * something each launch site has to remember to resolve.
   */
  setLaunchContext(ctx: LaunchVariableContext | null): void;
  /** DAP methods the backend lacks, for the UI to disable. */
  isUnsupported(feature: DapUnsupportedFeature): boolean;
}

const CONSOLE_CAP = 1000;

export function normalizeDebugPath(p: string): string {
  return p.replace(/\\/g, '/');
}

function sortEntries(entries: BreakpointEntry[]): BreakpointEntry[] {
  return [...entries].sort((a, b) => a.line - b.line);
}

/** Map a DAP output category to a console entry kind. */
export function outputKindFor(category: unknown): DebugConsoleEntry['kind'] | null {
  const cat = typeof category === 'string' ? category : 'console';
  if (cat === 'telemetry') return null; // noise
  if (cat === 'stderr') return 'err';
  if (cat === 'stdout') return 'out';
  return 'info'; // console / important / center
}

// -- Watch slice bookkeeping -------------------------------------------------

/**
 * Watches are stored per DAP session so a restart does not silently inherit
 * (or lose) the previous session's rows, while `state.watches` stays a plain
 * array of the ACTIVE session's rows for the components that read it.
 */
function readWatchesFor(s: DebugState, sessionId: string | null): DebugWatchRow[] {
  if (!sessionId) return s.watches;
  return s.watchesBySession[sessionId] ?? s.watches;
}

/** The single write path for watch rows, so both views never diverge. */
function setWatches(
  set: SetState,
  sessionId: string | null,
  rows: DebugWatchRow[],
): void {
  set((s) => {
    if (!sessionId) return { watches: rows };
    return { watches: rows, watchesBySession: { ...s.watchesBySession, [sessionId]: rows } };
  });
}

/**
 * Point the live `watches` view at a (possibly new) session's slice.
 *
 * `adopt` is the deliberate carry-over: a relaunch, and a first launch that
 * finds watches the user added beforehand (adding a watch, then pressing F5 is
 * a normal order), must not throw the list away. Results are cleared because
 * they belonged to a frame that no longer exists.
 */
function syncWatchView(
  set: SetState,
  sessionId: string | null,
  adopt?: readonly DebugWatchRow[] | null,
): void {
  if (!sessionId) return;
  set((s) => {
    const existing = s.watchesBySession[sessionId];
    const rows = existing ?? clearResults(adopt ?? []);
    if (s.watches === rows && existing !== undefined) return {};
    return existing !== undefined
      ? { watches: rows }
      : { watches: rows, watchesBySession: { ...s.watchesBySession, [sessionId]: rows } };
  });
}

function clearResults(rows: readonly DebugWatchRow[]): DebugWatchRow[] {
  return rows.map((r) => ({
    ...r,
    result: undefined,
    error: undefined,
    evaluatedAt: undefined,
    frameId: undefined,
  }));
}

let watchSeq = 0;

/**
 * Rows a `launch` should adopt for the session it is about to create. Set only
 * by `restart`; module scope rather than a parameter because `launch` forwards
 * its argument straight to the adapter as JSON and must not be polluted with
 * client state. Consumed (and cleared) on the next `launch`.
 */
let pendingWatchAdoption: DebugWatchRow[] | null = null;

/** Monotonic suffix so a fallback id never collides inside one session. */
function fallbackWatchId(): string {
  watchSeq += 1;
  return `w${watchSeq.toString(36)}`;
}

export const useDebugStore = create<DebugState>()(
  persist(
    (set, get) => ({
      breakpoints: {},
      session: null,
      console: [],
      variablesCache: {},
      watches: [],
      watchesBySession: {},
      inlineValues: [],
      inlineRange: null,
      unsupported: [],
      launchConfigFile: null,
      launchConfigWrite: null,
      launchContext: null,

      // -- Breakpoints ------------------------------------------------------

      toggleBreakpoint(path, line) {
        const key = normalizeDebugPath(path);
        set((s) => {
          const entries = s.breakpoints[key] ?? [];
          const exists = entries.some((e) => e.line === line);
          let next: Record<string, BreakpointEntry[]>;
          if (exists) {
            const remaining = sortEntries(entries.filter((e) => e.line !== line));
            next = { ...s.breakpoints };
            if (remaining.length > 0) next[key] = remaining;
            else delete next[key];
          } else {
            next = { ...s.breakpoints, [key]: sortEntries([...entries, { line, enabled: true }]) };
          }
          return { breakpoints: next };
        });
        // Push to the live adapter best-effort (no-op without a session).
        const sess = get().session;
        if (sess && sess.status !== 'terminated' && sess.status !== 'error') {
          void dapSetBreakpoints(
            sess.id,
            key,
            (get().breakpoints[key] ?? []).map((e) => e.line),
          ).catch(() => {});
        }
      },

      setBreakpoints(path, lines) {
        const key = normalizeDebugPath(path);
        set((s) => {
          const next = { ...s.breakpoints };
          const sorted = [...lines].sort((a, b) => a - b).map((line) => ({ line, enabled: true }));
          if (sorted.length > 0) next[key] = sorted;
          else delete next[key];
          return { breakpoints: next };
        });
        const sess = get().session;
        if (sess && sess.status !== 'terminated' && sess.status !== 'error') {
          void dapSetBreakpoints(sess.id, key, get().breakpoints[key]?.map((e) => e.line) ?? []).catch(
            () => {},
          );
        }
      },

      setBreakpointEnabled(path, line, enabled) {
        const key = normalizeDebugPath(path);
        set((s) => {
          const entries = s.breakpoints[key];
          if (!entries?.some((e) => e.line === line)) return {};
          return {
            breakpoints: {
              ...s.breakpoints,
              [key]: entries.map((e) => (e.line === line ? { ...e, enabled } : e)),
            },
          };
        });
      },

      clearBreakpointsFor(path) {
        const key = normalizeDebugPath(path);
        set((s) => {
          if (!s.breakpoints[key]) return {};
          const next = { ...s.breakpoints };
          delete next[key];
          return { breakpoints: next };
        });
        const sess = get().session;
        if (sess && sess.status !== 'terminated' && sess.status !== 'error') {
          void dapSetBreakpoints(sess.id, key, []).catch(() => {});
        }
      },

      clearAllBreakpoints() {
        const paths = Object.keys(get().breakpoints);
        set({ breakpoints: {} });
        const sess = get().session;
        if (sess && sess.status !== 'terminated' && sess.status !== 'error') {
          for (const p of paths) void dapSetBreakpoints(sess.id, p, []).catch(() => {});
        }
      },

      // -- Session lifecycle -----------------------------------------------

      async launch(rawConfig) {
        // `${workspaceFolder}` and friends are expanded HERE, once, for every
        // launch path (the picker, the launch bar's own Start, the command
        // palette's startDebugging, and the restart relaunch fallback). Doing
        // it at the call sites left the synthesized default's literal
        // `cwd: "${workspaceFolder}"` reaching debugpy verbatim, because the
        // backend passes the configuration through untouched.
        //
        // The context is refreshed from live app state on every launch and then
        // overlaid with anything a caller pinned via `setLaunchContext`, so
        // "launch resolves variables" cannot be forgotten by a new entry point.
        const ctx = { ...(await buildLaunchContext()), ...(get().launchContext ?? {}) };
        const config = resolveLaunchConfig(rawConfig, ctx);
        const program = config.program ?? '';
        // Watches added before any session existed - or handed over by a
        // restart - belong to whatever session starts next.
        const adopt = pendingWatchAdoption ?? (get().session ? null : get().watches);
        pendingWatchAdoption = null;
        set({
          session: {
            id: '',
            adapterType: config.type,
            program,
            status: 'starting',
            error: null,
            threads: [],
            frames: [],
            activeThreadId: null,
            frameId: null,
            scopes: [],
            launchConfig: config,
            restarting: false,
          },
          // A fresh session starts with no inline values: they belong to the
          // previous frame.
          inlineValues: [],
          inlineRange: null,
        });
        appendConsole(set, { kind: 'info', text: `Starting ${config.type} debugger…` });
        try {
          const res = await dapLaunch(JSON.stringify(config));
          set((s) => ({
            session:
              s.session && s.session.status === 'starting'
                ? { ...s.session, id: res.sessionId, status: 'running' }
                : s.session,
          }));
          // A new session starts with an empty watch list unless there were
          // watches to adopt.
          syncWatchView(set, res.sessionId, adopt);
          // Replay every stored breakpoint into the fresh session. The backend
          // stores pre-`initialized` sets and replays them itself, so pushing
          // immediately is safe either way.
          const bps = get().breakpoints;
          for (const [path, entries] of Object.entries(bps)) {
            if (entries.length === 0) continue;
            void dapSetBreakpoints(res.sessionId, path, entries.map((e) => e.line)).catch(() => {});
          }
          return true;
        } catch (e) {
          const message = String((e as Error)?.message ?? e);
          set((s) => ({
            session: s.session
              ? { ...s.session, status: 'error', error: message }
              : s.session,
          }));
          appendConsole(set, {
            kind: 'err',
            text: /invoke|backend/i.test(message)
              ? 'Debugger backend unavailable - launch failed.'
              : `Launch failed: ${message}`,
          });
          return false;
        }
      },

      async disconnect(terminate = true) {
        const sess = get().session;
        if (!sess) return;
        if (sess.id) {
          try {
            await dapDisconnect(sess.id, terminate);
          } catch {
            /* transport may already be dead */
          }
        }
        // A session is dead either way (see lib/api/dap.ts: the backend kills
        // the child regardless of `terminate`), so the watches of the dead
        // session are parked in `watchesBySession` and only the live view is
        // cleared. Restart therefore finds them again.
        set((s) => ({
          session: s.session
            ? { ...s.session, status: 'terminated', frames: [], frameId: null, scopes: [] }
            : null,
          variablesCache: {},
          watches: [],
          inlineValues: [],
          inlineRange: null,
        }));
        appendConsole(set, { kind: 'info', text: 'Debugger stopped.' });
      },

      /** Toolbar "stop" - end the debuggee. The default disconnect semantic. */
      async stop() {
        await get().disconnect(true);
      },

      /**
       * "Detach" - ask the adapter to leave the debuggee running. Best effort
       * on this backend (it kills the child anyway), but the intent is
       * distinct from `stop()` and a future backend that honours the DAP will
       * get it for free.
       */
      async detach() {
        await get().disconnect(false);
      },

      /**
       * DAP `restart` with a relaunch fallback.
       *
       * The backend has no `dap_restart` command, so the first attempt always
       * fails there today - and it is still the right first attempt, because
       * a real adapter-side restart preserves state the client knows nothing
       * about (a live node inspector, an already-attached child). When it is
       * unsupported, the store relaunches from the remembered configuration,
       * which is what the button has to do to be worth clicking.
       */
      async restart() {
        const sess = get().session;
        if (!sess) return false;
        const config = sess.launchConfig;
        if (!config) {
          appendConsole(set, {
            kind: 'err',
            text: 'Cannot restart: the launch configuration for this session is not known.',
          });
          return false;
        }
        if (sess.restarting) return false;
        set((s) => (s.session ? { session: { ...s.session, restarting: true } } : {}));

        try {
          await withDapFallback('restart', 'dap_restart', () => dapRestart(sess.id));
          set((s) => (s.session ? { session: { ...s.session, restarting: false } } : {}));
          appendConsole(set, { kind: 'info', text: 'Debugger restarted.' });
          return true;
        } catch (e) {
          if (!isDapUnsupportedError(e)) {
            set((s) => (s.session ? { session: { ...s.session, restarting: false } } : {}));
            appendConsole(set, {
              kind: 'err',
              text: `Restart failed: ${String((e as Error)?.message ?? e)}`,
            });
            return false;
          }
          markUnsupported(set, 'restart');
          appendConsole(set, {
            kind: 'info',
            text: 'This debug adapter build has no restart request - relaunching the session instead.',
          });
        }

        // Fallback: full relaunch. The watch rows are handed to `launch` as the
        // carry-over so the list survives a restart, which is the one case the
        // user cannot do anything about if it does not.
        pendingWatchAdoption = readWatchesFor(get(), get().session?.id ?? null);
        await get().disconnect(true);
        const ok = await get().launch(config);
        set((s) => (s.session ? { session: { ...s.session, restarting: false } } : {}));
        return ok;
      },

      async continueRun() {
        const sess = get().session;
        if (!sess?.id || sess.status !== 'paused') return;
        try {
          await dapContinue(sess.id, sess.activeThreadId ?? undefined);
        } catch (e) {
          appendConsole(set, { kind: 'err', text: `Continue failed: ${String(e)}` });
        }
      },

      async pause() {
        const sess = get().session;
        if (!sess?.id || sess.status !== 'running') return;
        try {
          await dapPause(sess.id, sess.activeThreadId ?? undefined);
        } catch (e) {
          appendConsole(set, { kind: 'err', text: `Pause failed: ${String(e)}` });
        }
      },

      async stepOver() {
        const sess = get().session;
        if (!sess?.id || sess.status !== 'paused') return;
        try {
          await dapStepOver(sess.id, sess.activeThreadId ?? undefined);
        } catch (e) {
          appendConsole(set, { kind: 'err', text: `Step failed: ${String(e)}` });
        }
      },

      async stepIn() {
        const sess = get().session;
        if (!sess?.id || sess.status !== 'paused') return;
        try {
          await dapStepIn(sess.id, sess.activeThreadId ?? undefined);
        } catch (e) {
          appendConsole(set, { kind: 'err', text: `Step failed: ${String(e)}` });
        }
      },

      async stepOut() {
        const sess = get().session;
        if (!sess?.id || sess.status !== 'paused') return;
        try {
          await dapStepOut(sess.id, sess.activeThreadId ?? undefined);
        } catch (e) {
          appendConsole(set, { kind: 'err', text: `Step failed: ${String(e)}` });
        }
      },

      // -- Event reducer ---------------------------------------------------

      onDapEvent(payload) {
        const sess = get().session;
        if (!sess || payload.sessionId !== sess.id) return;
        const body = payload.body ?? {};

        switch (payload.event) {
          case 'initialized': {
            appendConsole(set, { kind: 'info', text: 'Debugger initialized.' });
            break;
          }

          case 'output': {
            const kind = outputKindFor(body.category);
            if (!kind) break;
            const text = typeof body.output === 'string' ? body.output : '';
            if (text.length === 0) break;
            appendConsole(set, { kind, text });
            break;
          }

          case 'stopped': {
            // Backend re-emits stopped as {haruSnapshot:{threads,stackTrace}, body:<dap body>}.
            const snap = (body.haruSnapshot ?? {}) as {
              threads?: DapThread[];
              stackTrace?: DapFrame[];
            };
            const inner = (body.body ?? body) as { threadId?: number };
            const threads = Array.isArray(snap.threads) ? snap.threads : [];
            const frames = Array.isArray(snap.stackTrace) ? snap.stackTrace : [];
            const activeThreadId =
              inner.threadId ?? threads[0]?.id ?? sess.activeThreadId ?? null;
            const frameId = frames[0]?.id ?? null;
            set((s) =>
              s.session
                ? {
                    session: {
                      ...s.session,
                      status: 'paused',
                      threads,
                      frames,
                      activeThreadId,
                      frameId,
                      scopes: [],
                    },
                    variablesCache: {},
                    // Inline values belong to the frame that just went away.
                    inlineValues: [],
                    inlineRange: null,
                  }
                : {},
            );
            void get().refreshContext();
            void get().evalWatches();
            break;
          }

          case 'continued': {
            set((s) =>
              s.session
                ? {
                    session: {
                      ...s.session,
                      status: 'running',
                      frames: [],
                      frameId: null,
                      scopes: [],
                    },
                    variablesCache: {},
                    inlineValues: [],
                    inlineRange: null,
                  }
                : {},
            );
            // Watches stay listed but stop claiming values that are not there.
            const sid = get().session?.id ?? null;
            setWatches(set, sid, markWatchesUnavailable(readWatchesFor(get(), sid), 'not paused'));
            break;
          }

          case 'terminated':
          case 'exited': {
            const reason =
              payload.event === 'exited'
                ? `Process exited (code ${body.exitCode ?? '?'}).`
                : typeof body.message === 'string'
                  ? `Session ended: ${body.message}`
                  : 'Session ended.';
            set((s) =>
              s.session
                ? {
                    session: {
                      ...s.session,
                      status: 'terminated',
                      frames: [],
                      frameId: null,
                      scopes: [],
                    },
                    variablesCache: {},
                    inlineValues: [],
                    inlineRange: null,
                  }
                : {},
            );
            const sid = get().session?.id ?? null;
            setWatches(set, sid, markWatchesUnavailable(readWatchesFor(get(), sid), 'session ended'));
            appendConsole(set, { kind: 'info', text: reason });
            break;
          }

          default:
            break;
        }
      },

      // -- Evaluation / variables ------------------------------------------

      /**
       * DAP `evaluate`. The Debug Console calls this with `context: 'repl'`;
       * watches go through `evalWatches` instead so they never print into the
       * console.
       *
       * The result is clipped to `REPL_RESULT_CAP` for display - a debuggee can
       * legitimately return megabytes (`self.buf`) and the console ring is
       * capped at 1,000 entries, so an unclipped dump is a memory problem, not
       * a display problem. The UNtruncated result is still returned to the
       * caller, so a caller that wants the full value has it.
       */
      async evaluate(expression, context = 'repl') {
        const sess = get().session;
        const expr = expression.trim();
        if (!expr) return null;
        appendConsole(set, { kind: 'repl', text: expr });
        if (!sess?.id || sess.status === 'terminated' || sess.status === 'error') {
          appendConsole(set, { kind: 'err', text: 'No active debug session.' });
          return null;
        }
        const frameId = sess.frameId ?? null;
        const req =
          context === 'watch'
            ? buildWatchRequest(sess.id, expr, frameId)
            : buildReplRequest(sess.id, expr, frameId);
        try {
          const res = await dapEvaluateRaw(req);
          const { text, truncated } = truncateReplResult(res.result, REPL_RESULT_CAP);
          appendConsole(set, {
            kind: 'out',
            text: res.type && !truncated ? `${text} (${res.type})` : text,
          });
          return res;
        } catch (e) {
          appendConsole(set, { kind: 'err', text: String((e as Error)?.message ?? e) });
          return null;
        }
      },

      async loadVariables(variablesReference) {
        if (!variablesReference || variablesReference < 0) return [];
        const cached = get().variablesCache[variablesReference];
        if (cached) return cached;
        const sess = get().session;
        if (!sess?.id) return [];
        try {
          const vars = await dapVariables(sess.id, variablesReference);
          set((s) => ({ variablesCache: { ...s.variablesCache, [variablesReference]: vars } }));
          return vars;
        } catch (e) {
          appendConsole(set, {
            kind: 'err',
            text: `Failed to load variables: ${String((e as Error)?.message ?? e)}`,
          });
          return [];
        }
      },

      async refreshContext() {
        const sess = get().session;
        if (!sess?.id || sess.frameId == null) return;
        try {
          const scopes = await dapScopes(sess.id, sess.frameId);
          set((s) =>
            s.session ? { session: { ...s.session, scopes }, variablesCache: {} } : {},
          );
          for (const scope of scopes) {
            if (scope.expensive) continue;
            await get().loadVariables(scope.variablesReference);
          }
        } catch (e) {
          appendConsole(set, {
            kind: 'err',
            text: `Failed to refresh variables: ${String((e as Error)?.message ?? e)}`,
          });
        }
      },

      // -- Watch expressions -----------------------------------------------

      addWatch(expression) {
        const sid = get().session?.id ?? null;
        const current = readWatchesFor(get(), sid);
        const next = reduceAddWatch(current, expression, fallbackWatchId());
        if (!next.id) return;
        setWatches(set, sid, next.rows);
        void get().evalWatches();
      },

      removeWatch(id) {
        const sid = get().session?.id ?? null;
        setWatches(set, sid, reduceRemoveWatch(readWatchesFor(get(), sid), id));
      },

      editWatch(id, expression) {
        const sid = get().session?.id ?? null;
        const out = reduceEditWatch(readWatchesFor(get(), sid), id, expression);
        if (out.refusal === null && out.rows !== undefined) {
          setWatches(set, sid, out.rows);
        }
        if (out.refusal === 'empty') return 'empty';
        if (out.refusal === 'not-found') return 'not-found';
        void get().evalWatches();
        return 'ok';
      },

      moveWatch(from, to) {
        const sid = get().session?.id ?? null;
        setWatches(set, sid, reduceMoveWatch(readWatchesFor(get(), sid), from, to));
      },

      /**
       * Evaluate every watch with DAP `evaluate` + `context: 'watch'`.
       *
       * Runs only against a paused frame; otherwise the rows are marked
       * unavailable rather than left showing the previous stop's values. The
       * frame id is stamped on every reply so a slow watch that lands after the
       * user hit continue cannot resurrect a dead value.
       */
      async evalWatches() {
        const sess = get().session;
        const sid = sess?.id ?? null;
        const watches = readWatchesFor(get(), sid);
        if (watches.length === 0) return;
        if (!sess?.id || sess.frameId == null) {
          setWatches(set, sid, markWatchesUnavailable(watches, 'not paused'));
          return;
        }
        const frameId = sess.frameId;
        const evaluations: WatchEvaluation[] = await Promise.all(
          watches.map(async (w) => {
            const started = Date.now();
            try {
              const res = await dapEvaluateRaw(
                buildWatchRequest(sess.id, w.expression, frameId),
              );
              const clipped = truncateReplResult(res.result, REPL_RESULT_CAP);
              return {
                id: w.id,
                result: clipped.text,
                error: undefined,
                durationMs: Date.now() - started,
                truncated: clipped.truncated,
              };
            } catch (e) {
              return {
                id: w.id,
                result: undefined,
                error: String((e as Error)?.message ?? e),
                durationMs: Date.now() - started,
              };
            }
          }),
        );
        // The frame is re-read, not captured: if it moved on while the
        // evaluations were in flight the results are dropped.
        if (!sameFrame(get().session?.frameId ?? null, frameId)) return;
        setWatches(
          set,
          sid,
          applyWatchEvaluations(readWatchesFor(get(), sid), evaluations, frameId, Date.now()),
        );
      },

      /**
       * DAP `setExpression` - assign a new value to a watched expression.
       * Rejects with a `DapUnsupportedError` (backend has no `setExpression`);
       * the store marks the feature unsupported and the row keeps its value.
       */
      async setWatchValue(id, value) {
        const sess = get().session;
        const sid = sess?.id ?? null;
        const row = readWatchesFor(get(), sid).find((w) => w.id === id);
        if (!row) return false;
        if (!sess?.id || sess.frameId == null) {
          appendConsole(set, { kind: 'err', text: 'Not paused - cannot set a value.' });
          return false;
        }
        try {
          const res = await withDapFallback('setExpression', 'dap_set_expression', () =>
            dapSetExpression(sess.id!, row.expression, value, sess.frameId, 'watch'),
          );
          setWatches(
            set,
            sid,
            readWatchesFor(get(), sid).map((w) =>
              w.id === id
                ? { ...w, result: res.result, error: undefined, evaluatedAt: Date.now() }
                : w,
            ),
          );
          return true;
        } catch (e) {
          if (isDapUnsupportedError(e)) {
            markUnsupported(set, 'setExpression');
            appendConsole(set, { kind: 'info', text: e.message });
            return false;
          }
          appendConsole(set, {
            kind: 'err',
            text: `Set value failed: ${String((e as Error)?.message ?? e)}`,
          });
          return false;
        }
      },

      // -- Inline values ---------------------------------------------------

      /**
       * Map the paused frame's variables onto the visible lines.
       *
       * Sources are the `variablesReference`s already fetched for the
       * Variables pane, tagged with their scope depth so an inner `total` beats
       * an outer one. Expensive scopes are skipped: expanding them to decorate
       * the gutter is exactly the request the DAP `expensive` flag exists to
       * avoid. When no frame is selected the previous values are kept and an
       * empty array is returned - the editor is mid-scroll, not mid-session.
       */
      async getInlineValues(range, lines) {
        const sess = get().session;
        if (!sess?.id || sess.frameId == null || sess.status !== 'paused') return [];
        const candidates = collectInlineCandidates(get().session!, get().variablesCache);
        if (candidates.length === 0) return [];
        const values = mapInlineValues(candidates, lines, range, sess.frameId);
        set({ inlineValues: values, inlineRange: range });
        return values;
      },

      clearInlineValues() {
        set({ inlineValues: [], inlineRange: null });
      },

      /**
       * Edit an inline value in place. DAP `setExpression` with the row's
       * `expression` (the adapter's `evaluateName` when it gave one, e.g.
       * `self.total`, not the bare display name), then re-fetch the scope so
       * the gutter and the Variables pane agree.
       */
      async setInlineValue(line, name, value) {
        const sess = get().session;
        if (!sess?.id || sess.frameId == null) {
          appendConsole(set, { kind: 'err', text: 'Not paused - cannot edit a value.' });
          return false;
        }
        const target =
          findInlineValueIn(get().inlineValues, line, name) ??
          findInlineValueIn(get().inlineValues, line, name.replace(/.*\./, ''));
        if (!target) return false;
        try {
          await withDapFallback('setExpression', 'dap_set_expression', () =>
            dapSetExpression(sess.id!, target.expression, value, sess.frameId, 'watch'),
          );
        } catch (e) {
          if (isDapUnsupportedError(e)) {
            markUnsupported(set, 'setExpression');
            appendConsole(set, { kind: 'info', text: e.message });
            return false;
          }
          appendConsole(set, {
            kind: 'err',
            text: `Inline edit failed: ${String((e as Error)?.message ?? e)}`,
          });
          return false;
        }
        await get().refreshContext();
        return true;
      },

      // -- Launch configuration --------------------------------------------

      async loadLaunchConfig(projectRoot, program) {
        try {
          const fs = await tauriLaunchFileSystem();
          const file = await readLaunchConfigFile(projectRoot, fs, program);
          set({ launchConfigFile: file });
          return file;
        } catch (e) {
          set({
            launchConfigFile: {
              path: launchJsonPath(projectRoot),
              exists: false,
              valid: false,
              version: 0,
              configs: [],
              error: String((e as Error)?.message ?? e),
              synthesized: false,
            },
          });
          return null;
        }
      },

      async saveLaunchConfig(projectRoot, config, options) {
        // Write back into whichever file the last read found, so a project that
        // keeps its launch config at `.haru/launch.json` does not sprout a
        // second, near-empty `.vscode/launch.json` on the first save.
        const current = get().launchConfigFile;
        const relative =
          current && current.path.startsWith(projectRoot)
            ? launchRelativeFor(projectRoot, current.path)
            : null;
        const result = await writeLaunchConfigFile(
          projectRoot,
          config,
          await tauriLaunchFileSystem(),
          { ...(options ?? {}), ...(relative ? { relative } : {}) },
        );
        set({ launchConfigWrite: result });
        if (result.ok) {
          // Re-read so the UI shows exactly what is now on disk.
          await get().loadLaunchConfig(projectRoot, config.program);
        }
        return result;
      },

      setLaunchContext(ctx) {
        set({ launchContext: ctx });
      },

      isUnsupported(feature) {
        return get().unsupported.includes(feature) || isDapMethodUnsupported(feature);
      },
    }),
    {
      name: 'haru-debug-storage',
      version: 1,
      partialize: (state) => ({
        breakpoints: state.breakpoints,
      }),
    },
  ),
);

// -- Internal helpers --------------------------------------------------------

type SetState = (
  updater: (s: DebugState) => Partial<DebugState>,
) => void;

function appendConsole(
  set: SetState,
  entry: { kind: DebugConsoleEntry['kind']; text: string },
): void {
  set((s) => ({
    console: [...s.console, { ...entry, time: Date.now() }].slice(-CONSOLE_CAP),
  }));
}

/**
 * Record that the backend has no such DAP method. The module-level memo in
 * `capabilities.ts` is the authority; this mirrors it into the store so a
 * component can re-render off one subscription instead of calling a function
 * during render.
 */
function markUnsupported(set: SetState, feature: DapUnsupportedFeature): void {
  const all = unsupportedDapMethods();
  set((s) => ({ unsupported: [...new Set([...s.unsupported, ...all, feature])] }));
}

/**
 * Flatten the frame's scopes into inline-value candidates.
 *
 * `depth` is the index in `session.scopes`, which is the order the adapter
 * reported them in and the order the Variables pane renders - so it is also
 * the shadowing order, and a deeper scope wins a name collision.
 */
function collectInlineCandidates(
  session: DebugSessionState,
  cache: Record<number, DapVariable[]>,
): InlineCandidate[] {
  const out: InlineCandidate[] = [];
  session.scopes.forEach((scope, depth) => {
    if (scope.expensive) return;
    const vars = cache[scope.variablesReference];
    if (!vars) return;
    for (const v of vars) {
      if (!v.name) continue;
      out.push({
        name: v.name,
        value: v.value ?? '',
        type: v.type,
        evaluateName: v.evaluateName,
        variablesReference: v.variablesReference,
        depth,
      });
    }
  });
  return out;
}

function findInlineValueIn(
  values: readonly DapInlineValue[],
  line: number,
  name: string,
): DapInlineValue | undefined {
  return findInlineValue(values, line, name);
}

/**
 * The Tauri-backed file system for launch.json. Built lazily (and per call)
 * because `lib/api/files.ts` pulls in the project stores, which must not
 * become a static dependency of the debug store's module graph.
 */
/**
 * The current project root, or undefined outside a project. Lazily imported for
 * the same reason as the file system above: `haruStore` must not become a static
 * dependency of this module's graph.
 */
async function currentProjectRoot(): Promise<string | undefined> {
  try {
    const { useHaruStore } = await import('./haruStore');
    return useHaruStore.getState().currentProject?.path;
  } catch {
    return undefined;
  }
}

/**
 * Build the `${...}` context from live app state. Called by every launch entry
 * point so `launch` never has to be trusted to remember: the picker, the
 * command-palette `startDebugging` and a restart relaunch all land in the same
 * place.
 *
 * `env` is read off `globalThis` rather than `process.env` because this code
 * runs in the webview, where `process` does not exist - the Tauri side injects
 * what it wants to expose. Absent that, `${env:NAME}` is simply left as written.
 */
async function buildLaunchContext(): Promise<LaunchVariableContext> {
  const ctx: LaunchVariableContext = {};
  const workspaceFolder = await currentProjectRoot();
  if (workspaceFolder) ctx.workspaceFolder = workspaceFolder;
  try {
    const { useStore } = await import('./index');
    const st = useStore.getState();
    const active = st.slidePanelTabs.find((t) => t.path === st.slidePanelActiveTab);
    if (active && active.kind === 'text' && !active.path.startsWith('view:')) {
      ctx.file = active.path;
    }
  } catch {
    /* the shared store is optional here */
  }
  const env = (globalThis as { __HARU_LAUNCH_ENV__?: Record<string, string> }).__HARU_LAUNCH_ENV__;
  if (env) ctx.env = env;
  return ctx;
}

async function tauriLaunchFileSystem(): Promise<LaunchFileSystem> {
  const { readFile, writeFile, fsExists, fsCreateDir } = await import('../lib/api/files');
  return {
    exists: (path) => fsExists(path),
    read: (path) => readFile(path),
    write: (path, content) => writeFile(path, content),
    mkdir: (path) => fsCreateDir(path),
    readIfExists: async (path) => ((await fsExists(path)) ? readFile(path) : null),
  };
}

// -- Selectors used by UI ----------------------------------------------------

export const selectBreakpointEntries = (state: DebugState, path: string): BreakpointEntry[] =>
  state.breakpoints[normalizeDebugPath(path)] ?? [];

export const selectBreakpointLines = (state: DebugState, path: string): number[] =>
  selectBreakpointEntries(state, path).map((e) => e.line);

export const selectEnabledBreakpointLines = (state: DebugState, path: string): number[] =>
  selectBreakpointEntries(state, path)
    .filter((e) => e.enabled)
    .map((e) => e.line);

/** Watch rows for one session, whether or not it is the active one. */
export const selectWatchesForSession = (
  state: DebugState,
  sessionId: string | null,
): DebugWatchRow[] => {
  if (!sessionId) return state.watches;
  return state.watchesBySession[sessionId] ?? [];
};

/** True when the backend has no such method, so the UI should disable it. */
export const selectUnsupported = (state: DebugState): DapUnsupportedFeature[] => state.unsupported;

// -- Event bridge (idempotent singleton subscription) ------------------------

let _bridgeInit = false;

/** Subscribe the store to the backend `dap-event` stream once per app run. */
export function initDebugEvents(): Promise<void> {
  if (_bridgeInit) return Promise.resolve();
  _bridgeInit = true;
  return import('../lib/api/dap')
    .then((m) => m.subscribeDapEvents((payload) => useDebugStore.getState().onDapEvent(payload)))
    .then(() => {})
    .catch(() => {
      _bridgeInit = false;
    });
}

// -- Convenience helpers exported for command registration -------------------

/** Extension -> adapter id mapping used by startDebugging defaults. */
export function adapterForFile(path: string): string | null {
  const ext = (/\.([A-Za-z0-9]+)$/.exec(path)?.[1] ?? '').toLowerCase();
  switch (ext) {
    case 'ts':
    case 'tsx':
    case 'js':
    case 'jsx':
    case 'mjs':
    case 'cjs':
      return 'node';
    case 'py':
      return 'python';
    case 'rs':
      return 'lldb';
    case 'go':
      return 'delve';
    default:
      return null;
  }
}

/**
 * Start a debug session with sensible defaults for the active file.
 * Opens the Run & Debug side panel, resolves the adapter by extension
 * (ts/js?node, py?python, rs?lldb, go?delve), verifies it is installed and
 * launches with cwd = project root. Returns false when nothing was launched.
 */
export async function startDebugging(
  cfgOverrides: Partial<DapLaunchConfig> = {},
): Promise<boolean> {
  window.dispatchEvent(new CustomEvent('haru:open-debug-panel'));

  const projectPath = (await import('./haruStore')).useHaruStore.getState().currentProject?.path;
  const { useStore } = await import('./index');
  const st = useStore.getState();
  const notify = (msg: string) => st.addNotification(msg, 'error');

  const activeTab = st.slidePanelTabs.find((t) => t.path === st.slidePanelActiveTab);
  const activePath =
    activeTab && activeTab.kind === 'text' && !activeTab.path.startsWith('view:')
      ? activeTab.path
      : undefined;

  const program = cfgOverrides.program ?? activePath;
  const adapterType = cfgOverrides.type ?? (program ? adapterForFile(program) : null);

  if (!program || !adapterType) {
    notify('Open a .py/.rs/.go/.js/.ts file first - no debuggable file detected.');
    return false;
  }

  try {
    const adapters = await (await import('../lib/api/dap')).dapGetAdapters();
    const match = adapters.find((a) => a.id === adapterType);
    if (match && !match.installed) {
      notify(`${match.label} debug adapter is not installed — ${match.detail}`);
      return false;
    }
  } catch {
    notify('Debugger backend unavailable.');
    return false;
  }

  const config: DapLaunchConfig = {
    request: 'launch',
    stopOnEntry: false,
    args: [],
    ...(projectPath ? { cwd: projectPath } : {}),
    name: `Debug ${program.split(/[/\\]/).pop()}`,
    ...cfgOverrides,
    type: adapterType,
    program,
  };

  return useDebugStore.getState().launch(config);
}

/**
 * Toggle a breakpoint on the focused editor's current line (F9-style helper).
 * Reads the live Monaco editor registry instead of requiring component refs.
 */
export async function toggleBreakpointAtCurrentLine(): Promise<void> {
  const { monaco } = await import('../lib/editor/monacoSetup');
  const editors = monaco.editor.getEditors();
  if (editors.length === 0) return;
  const editor = editors.find((e) => e.hasTextFocus()) ?? editors[0];
  const model = editor.getModel();
  const pos = editor.getPosition();
  if (!model || !pos || model.isDisposed()) return;
  if (model.uri.scheme !== 'file') return;
  // Inverse of monacoSetup.pathToUri: "/C:/x/y.ts" -> "C:/x/y.ts".
  const p = decodeURIComponent(model.uri.path).replace(/^\/([A-Za-z]):\//, '$1:/');
  useDebugStore.getState().toggleBreakpoint(p, pos.lineNumber - 1);
}
