// DAP (Debug Adapter Protocol) frontend API - typed wrappers over the Rust
// backend commands in backend/src/dap/mod.rs.
//
// Line-base contract (verified against backend source):
//   - Breakpoint lines are 0-BASED on this side; the backend adds +1 on the
//     DAP wire and normalizes responses back to 0-based (mod.rs:501/521).
//   - Stack-frame lines/columns arrive 1-based from adapters but the backend
//     normalizes them to 0-BASED before emitting (session.rs:259-261,
//     "1-based wire -> 0-based UI"). Convert to 1-based for Monaco/events.
//
// Every command can reject when the Tauri backend is unavailable (e.g. running
// `npm run dev` without the Rust shell) - callers must catch and degrade.
import { invoke, listen } from '../transport';
import {
  buildSetExpressionRequest,
  type DapEvaluateContext,
  type DapEvaluateRequest,
} from '../dap/repl';

export interface DapAdapterInfo {
  id: string;
  type: string;
  label: string;
  /** The adapter binary itself is on PATH. Says nothing about its runtime deps. */
  installed: boolean;
  /**
   * Whether the adapter can actually run right now - for python that means
   * `import debugpy` succeeding in the resolved interpreter, not merely that a
   * `python` exists. `installed` is true while this is false, which is exactly
   * the case that used to produce a bare "initialize timed out".
   */
  available: boolean;
  /** Why it is (un)available, phrased for a tooltip: version + path, or the install command. */
  probeDetail: string;
  detail: string;
}

export interface DapLaunchConfig {
  type: string;
  request?: 'launch' | 'attach';
  program?: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
  stopOnEntry?: boolean;
  name?: string;
  port?: number;
  host?: string;
  [key: string]: unknown;
}

export interface DapLaunchResult {
  sessionId: string;
}

export interface DapBreakpoint {
  verified: boolean;
  line: number;
  id?: number;
}

export interface DapThread {
  id: number;
  name: string;
}

export interface DapSource {
  path?: string | null;
  name?: string | null;
}

export interface DapFrame {
  id: number;
  name: string;
  source?: DapSource | null;
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
}

export interface DapScope {
  name: string;
  variablesReference: number;
  expensive: boolean;
  namedVariables?: number;
  indexedVariables?: number;
}

export interface DapVariable {
  name: string;
  value: string;
  type?: string;
  variablesReference: number;
  namedVariables?: number;
  evaluateName?: string;
}

export interface DapEvaluateResult {
  result: string;
  variablesReference?: number;
  type?: string;
}

export interface DapStatusResult {
  status: string;
  error?: string;
  threads?: DapThread[];
  stackTrace?: DapFrame[];
  outputTail?: string[];
}

export interface DapSessionSummary {
  sessionId: string;
  adapterType: string;
  status: string;
  program: string;
}

/** Payload of the `dap-event` Tauri event: {sessionId, event, body}. */
export interface DapEventPayload {
  sessionId: string;
  event: string;
  body: Record<string, unknown>;
}

// -- Commands ----------------------------------------------------------------

export async function dapGetAdapters(): Promise<DapAdapterInfo[]> {
  return invoke<DapAdapterInfo[]>('dap_get_adapters');
}

export async function dapLaunch(configJson: string): Promise<DapLaunchResult> {
  return invoke<DapLaunchResult>('dap_launch', { configJson });
}

/** `lines` are 0-based; the backend converts to the 1-based wire format. */
export async function dapSetBreakpoints(
  sessionId: string,
  path: string,
  lines: number[],
): Promise<DapBreakpoint[]> {
  return invoke<DapBreakpoint[]>('dap_set_breakpoints', { sessionId, path, lines });
}

export async function dapContinue(sessionId: string, threadId?: number): Promise<void> {
  return invoke<void>('dap_continue', { sessionId, threadId: threadId ?? null });
}

export async function dapPause(sessionId: string, threadId?: number): Promise<void> {
  return invoke<void>('dap_pause', { sessionId, threadId: threadId ?? null });
}

export async function dapStepOver(sessionId: string, threadId?: number): Promise<void> {
  return invoke<void>('dap_step_over', { sessionId, threadId: threadId ?? null });
}

export async function dapStepIn(sessionId: string, threadId?: number): Promise<void> {
  return invoke<void>('dap_step_in', { sessionId, threadId: threadId ?? null });
}

export async function dapStepOut(sessionId: string, threadId?: number): Promise<void> {
  return invoke<void>('dap_step_out', { sessionId, threadId: threadId ?? null });
}

export async function dapThreads(sessionId: string): Promise<DapThread[]> {
  return invoke<DapThread[]>('dap_threads', { sessionId });
}

export async function dapStackTrace(
  sessionId: string,
  threadId: number,
  levels?: number,
): Promise<DapFrame[]> {
  return invoke<DapFrame[]>('dap_stack_trace', { sessionId, threadId, levels: levels ?? null });
}

export async function dapScopes(sessionId: string, frameId: number): Promise<DapScope[]> {
  return invoke<DapScope[]>('dap_scopes', { sessionId, frameId });
}

export async function dapVariables(
  sessionId: string,
  variablesReference: number,
  filter?: string,
  start?: number,
  count?: number,
): Promise<DapVariable[]> {
  return invoke<DapVariable[]>('dap_variables', {
    sessionId,
    variablesReference,
    filter: filter ?? null,
    start: start ?? null,
    count: count ?? null,
  });
}

export async function dapEvaluate(
  sessionId: string,
  expression: string,
  frameId?: number,
  context?: string,
): Promise<DapEvaluateResult> {
  return dapEvaluateRaw({
    sessionId,
    expression,
    frameId: frameId ?? null,
    context: (context ?? null) as DapEvaluateContext | null,
  });
}

/**
 * `evaluate` with the argv spelled out, so the wire shape can be constructed
 * and asserted in one place (see `lib/dap/repl.ts`). `frameId` and `context`
 * are `number | null` / `string | null` rather than optional: the Rust command
 * takes `Option<i64>` / `Option<String>`, and `undefined` would serialise the
 * whole key away instead of sending an explicit null.
 */
export async function dapEvaluateRaw(req: DapEvaluateRequest): Promise<DapEvaluateResult> {
  return invoke<DapEvaluateResult>('dap_evaluate', {
    sessionId: req.sessionId,
    expression: req.expression,
    frameId: req.frameId,
    context: req.context,
  });
}

/**
 * DAP `setExpression` - assign a new value to an expression already known to
 * the debuggee. This is what backs both "set this watch's value" and "edit an
 * inline value in place".
 *
 * NOT IMPLEMENTED IN THE BACKEND. There is no `dap_set_expression` in
 * `generate_handler!` (backend/src/lib.rs:2304-2319) and no DAP request that
 * reaches `setExpression` from `backend/src/dap/mod.rs`. Calling this rejects
 * with a "command not found" error; wrap it in
 * `withDapFallback('setExpression', ...)` from `lib/dap/capabilities.ts` so
 * the feature is marked unsupported once instead of erroring on every edit.
 */
export async function dapSetExpression(
  sessionId: string,
  expression: string,
  value: string,
  frameId?: number | null,
  context?: string | null,
): Promise<DapEvaluateResult> {
  const req = buildSetExpressionRequest(
    sessionId,
    expression,
    value,
    frameId,
    (context as DapEvaluateContext | null | undefined) ?? 'watch',
  );
  return invoke<DapEvaluateResult>('dap_set_expression', { ...req });
}

/**
 * DAP `restart` - ask the adapter to stop the debuggee and start it again from
 * the same launch configuration, keeping breakpoints.
 *
 * NOT IMPLEMENTED IN THE BACKEND. `dap_restart` is not registered, and
 * `SessionShared.capabilities` (which holds the adapter's `initialize`
 * capabilities, including `supportsRestartRequest`) is never surfaced to the
 * frontend, so there is no way to ask in advance. The store therefore falls
 * back to disconnect + relaunch with the remembered configuration, which is
 * behaviourally equivalent minus adapter-side state.
 */
export async function dapRestart(sessionId: string, arguments_?: Record<string, unknown>): Promise<void> {
  return invoke<void>('dap_restart', arguments_ ? { sessionId, arguments: arguments_ } : { sessionId });
}

export async function dapStatus(sessionId: string): Promise<DapStatusResult> {
  return invoke<DapStatusResult>('dap_status', { sessionId });
}

export async function dapListSessions(): Promise<DapSessionSummary[]> {
  return invoke<DapSessionSummary[]>('dap_list_sessions');
}

/**
 * DAP `disconnect`.
 *
 * `terminate: true`  - "stop": the debuggee is ended. This is the toolbar
 *   button's meaning and the default.
 * `terminate: false` - "detach": the adapter is told to leave the debuggee
 *   running. The backend does NOT honour the difference faithfully: after the
 *   graceful 1s `disconnect` request it calls `kill_child()` unconditionally
 *   (backend/src/dap/mod.rs:351-357), so a launched debuggee dies either way.
 *   Detach is therefore only meaningful for an adapter driving a process the
 *   backend did not spawn itself, and the store still reports the session as
 *   terminated because that is what the client observes.
 *
 * There is no separate `terminate` command on this backend; `terminate` is the
 * `disconnect` argument, which is why the same wrapper serves both.
 */
export async function dapDisconnect(sessionId: string, terminate?: boolean): Promise<void> {
  return invoke<void>('dap_disconnect', { sessionId, terminate: terminate ?? null });
}

// -- Checkpoint / rewind ------------------------------------------------------
//
// Placement note: `harness_revert` is a harness command, not a DAP one, and it
// canonically belongs next to `lib/api/harness.ts`. This change is not allowed
// to edit that file, so the wrapper lives here, in the one other api module it
// is permitted to extend. Moving it to `harness.ts` is a pure file move.
//
// Backend: `agent::revert::commands::harness_revert` (agent/revert.rs:134):
//
//     harness_revert(app_handle, dir, session_id: String)
//         -> serde_json::Value  /* { "restored": usize } */
//
// What it actually does, from `revert_session` (agent/revert.rs:101-126):
// before each file write made *by the harness*, `maybe_snapshot_before_write`
// copies the pre-write content into `{app_data}/reverts/{session_id}/` and
// appends `original \t snapshot` to `index.tsv` beside it. Revert replays that
// index: it copies each snapshot back over its original path.
//
// So the honest scope is narrow and the UI must say so: it restores the
// *pre-agent* content of files Haru itself wrote in that session, and only
// those. It does not touch the chat, the task list, lessons, git state, or
// files you edited yourself, and a file the agent created (there was nothing to
// snapshot) is not deleted. It is a file-level undo with no turn cursor, so the
// conversation still claims the work happened - the panel says that too.

export interface HarnessRevertResult {
  restored: number;
}

export type RevertRefusal = 'no-snapshots' | 'unknown';

export interface RevertFailure {
  refusal: RevertRefusal;
  message: string;
  detail: string;
}

/**
 * Restore the pre-edit snapshots for one session. Resolves with the number of
 * files restored; rejects when the session has no snapshot index at all, which
 * is the common case for a session that never wrote a file.
 */
export async function harnessRevert(
  dir: string,
  sessionId: string,
): Promise<HarnessRevertResult> {
  const raw = await invoke<{ restored?: number } | number>('harness_revert', { dir, sessionId });
  const fromObject = typeof raw === 'object' && raw !== null ? raw.restored : undefined;
  const restored = typeof raw === 'number' ? raw : fromObject;
  return { restored: typeof restored === 'number' && Number.isFinite(restored) ? restored : 0 };
}

export interface SnapshotSource {
  path: string;
  original: string | null;
  current: string | null;
  binary: boolean;
  too_large: boolean;
}

/** Before/after text for a thread that ran in the project checkout. */
export function harnessSnapshotSources(
  dir: string,
  sessionId: string,
  extraPaths: string[] = [],
): Promise<SnapshotSource[]> {
  return invoke<SnapshotSource[]>('harness_snapshot_sources', {
    dir,
    sessionId,
    extraPaths,
  });
}

/**
 * "no revert index for session {id}: {io error}" (agent/revert.rs:104) is a
 * refusal, not a crash - it means the agent never wrote a file this session.
 * Rendering it as a red failure would be wrong, so it gets its own kind.
 */
export function classifyRevertError(error: unknown): RevertFailure {
  const detail =
    error instanceof Error
      ? error.message
      : typeof error === 'string'
        ? error
        : String((error as { message?: string })?.message ?? error ?? '');
  const refusal: RevertRefusal = /no revert index/i.test(detail) ? 'no-snapshots' : 'unknown';
  return {
    refusal,
    message:
      refusal === 'no-snapshots'
        ? 'This session has no file snapshots, so there is nothing to rewind. Haru only snapshots files it writes itself.'
        : 'Could not rewind this session.',
    detail,
  };
}

// -- Event subscription ------------------------------------------------------

/**
 * Subscribe to the backend's multiplexed `dap-event` stream. The returned
 * promise resolves to an unsubscribe function. When `sessionId` is provided
 * only events belonging to that session are forwarded.
 */
export function subscribeDapEvents(
  fn: (payload: DapEventPayload) => void,
  sessionId?: string,
): Promise<() => void> {
  return listen<{ sessionId: string; event: string; body: Record<string, unknown> }>(
    'dap-event',
    (payload) => {
      if (!payload || typeof payload.event !== 'string') return;
      if (sessionId && payload.sessionId !== sessionId) return;
      fn(payload);
    },
  ).then((unlisten) => () => unlisten());
}
