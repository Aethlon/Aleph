import { globalEventBus } from './event-bus';
import type { StreamEvent } from './types';
import { getTransport, invoke, listen, type UnlistenFn } from '../../transport';
import { projectRuntimeBusEvent } from '../../../store/runtimeEventStore';

/**
 * Persistent bridge from Tauri events to the in-process event bus.
 *
 * The Rust backend (harness loop, sub-agent runner, background jobs) emits
 * `agent-stream:*` and `session.*` events. This module registers ONE set of
 * listeners for the app's lifetime and forwards every payload onto
 * `globalEventBus` — so React hooks and the SessionProcessor see backend
 * events even when no `startAgentStream` session is active.
 *
 * Payloads are normalized to the canonical `StreamEvent` shape when they come
 * from the legacy `agent-stream:*` names (the backend already sends the
 * `{type, ...}` envelope).
 */

/**
 * Canonical in-process bus names. The transport normalises a bus name to the
 * wire spelling (`session.tool.approval_pending` -> `session-tool-approval_pending`),
 * so the hand-maintained listen/bus pairs are gone: one name per event.
 */
const BRIDGE_EVENTS: ReadonlyArray<string> = [
  'agent-stream:text_delta',
  'agent-stream:reasoning_delta',
  'agent-stream:tool_call_start',
  'agent-stream:tool_call_end',
  'agent-stream:file_changed',
  'agent-stream:step_finish',
  'agent-stream:finish',
  'agent-stream:error',
  'agent-stream:phase_entered',
  'agent-stream:memory_updated',
  'agent-stream:intent',
  'agent-stream:plan_pending',
  'agent-stream:plan_approved',
  'agent-stream:plan_rejected',
  'agent-stream:tool_approval_pending',
  'agent-stream:tool_approval_resolved',
  'agent-stream:task_done',
  'agent-stream:subagent_progress',
  'agent-stream:sub_agent_progress',
  'agent-stream:verification_failed',
  'background.job.started',
  'background.job.completed',
  'background.job.failed',
  'indexing-progress',
  'indexing-error',
  'indexing-done',
  // Canvas components. This is the single Tauri listener; both preview hosts
  // subscribe on `globalEventBus` instead of listening on the WebView again.
  'component.saved',
  'component.deleted',
  // ARK Quality Gate: one listener set, consumed by the Review -> Quality panel.
  'quality.check.started',
  'quality.check.completed',
  'quality.violation',
];

/** Pass-through session events, still under their canonical dotted names. */
const SESSION_EVENTS: ReadonlyArray<string> = [
  'session.subagent.started',
  'session.subagent.progress',
  'session.subagent.ended',
  'session.subagent.failed',
  'session.phase.entered',
  'session.memory.updated',
  'session.context.snapshot',
  'session.compaction.started',
  'session.compaction.ended',
  'session.context.truncated',
  'session.provider.waiting',
  'session.provider.backoff',
  'session.provider.streaming',
  'session.provider.stall',
  'session.provider.responded',
  'session.provider.cancelled',
  'session.instructions.updated',
  'session.verification.failed',
  'session.verification.passed',
  'session.tool.blocked',
  'session.loop.alternating',
  'session.loop.semantic',
  'session.memory.refreshed',
  'session.steer.delivered',
  'session.steer.queued',
  'session.steer.undelivered',
  'session.notice',
  'session.run.recovery',
  'session.step.started',
  'session.step.ended',
  'session.intent',
  'session.impact.gate',
  'session.plan.awaiting',
  'session.plan.approved',
  'session.plan.rejected',
  'session.plan.expired',
  'session.tool.approval_pending',
  'session.tool.approval_resolved',
  'session.planflow.ready',
  'session.todos.updated',
  'session.reasoning.delta',
  'session.reasoning.ended',
  'session.text.delta',
  'session.text.ended',
  'session.tool.started',
  'session.tool.failed',
  'session.tool.success',
  'session.finish',
  'session.error',
  'remote.credential_required',
  'supervision.task',
  'supervision.dispatch',
  'supervision.message',
  'supervision.gate',
];

let initialized = false;
let unlistenFns: UnlistenFn[] = [];
const SEQ_KEY = 'haru:event-seq';
/** Last sequence delivered to this window's bus, persisted in sessionStorage.
 *  Per-window (not localStorage) so a newly opened window still replays the
 *  events published while it did not exist. */
let lastSeq = readSeq();
let replaying = false;
let replayBuffer: { bus: string; payload: unknown; seq: number | null }[] = [];
let windowReplayBound = false;
let windowReplayCleanup: (() => void) | null = null;

interface BusEventDto {
  event: string;
  payload: unknown;
  seq: number;
  ts_ms: number;
}

function readSeq(): number {
  try {
    const raw = typeof sessionStorage === 'undefined' ? null : sessionStorage.getItem(SEQ_KEY);
    const parsed = raw ? Number(raw) : 0;
    return Number.isFinite(parsed) && parsed > 0 ? Math.floor(parsed) : 0;
  } catch {
    return 0;
  }
}

function writeSeq(seq: number) {
  lastSeq = seq;
  try {
    if (typeof sessionStorage !== 'undefined') sessionStorage.setItem(SEQ_KEY, String(seq));
  } catch {
    /* private mode / quota: live replay still works for this session */
  }
}

function seqOf(payload: unknown): number | null {
  if (typeof payload !== 'object' || payload === null) return null;
  const value = (payload as Record<string, unknown>).__haru_seq;
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function deliver(bus: string, payload: unknown) {
  const seq = seqOf(payload);
  if (seq !== null) {
    if (seq <= lastSeq) return;
    writeSeq(seq);
  }
  globalEventBus.emit(bus, payload);
  // Additive runtime projection (ARK/Core timeline). It reads the same
  // payload, keeps its own bounded store, and never throws: the conversation
  // handlers above stay the only owners of messages and tool traces.
  projectRuntimeBusEvent(bus, payload);
}

function bufferOrDeliver(bus: string, payload: unknown) {
  if (!replaying) {
    deliver(bus, payload);
    return;
  }
  replayBuffer.push({ bus, payload, seq: seqOf(payload) });
}

/**
 * Fetch the durable control events the WebView missed. Token deltas are not
 * persisted (they are cosmetic and high-volume); the durable region replays
 * tool, approval, phase, finish and error events, while recent deltas remain
 * in the backend ring for the live path.
 */
async function fetchReplay(): Promise<void> {
  if (!getTransport().isAvailable()) return;
  try {
    const events = await invoke<BusEventDto[]>('harness_bus_events_since', {
      after: lastSeq,
      limit: 2_000,
    });
    for (const evt of events) {
      if (!evt || typeof evt.seq !== 'number' || evt.seq <= lastSeq) continue;
      // Add the cursor to the payload so downstream code can reason about
      // ordering the same way the live Tauri path does.
      const payload =
        typeof evt.payload === 'object' && evt.payload !== null
          ? { ...(evt.payload as Record<string, unknown>), __haru_seq: evt.seq, __haru_ts: evt.ts_ms }
          : evt.payload;
      deliver(evt.event, payload);
    }
  } catch (err) {
    // A missing command is normal in web dev / older backends. A real failure
    // must not block the live listeners that are already registered.
    console.warn('[bridge] durable replay failed', err);
  }
}

/** Replay after a focus/visibility regain, while buffering live events. */
export async function replayHarnessEvents(): Promise<void> {
  if (!getTransport().isAvailable()) return;
  if (replaying) return;
  replaying = true;
  try {
    await fetchReplay();
  } finally {
    replaying = false;
    const buffered = replayBuffer.sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
    replayBuffer = [];
    for (const item of buffered) deliver(item.bus, item.payload);
  }
}

function bindWindowReplay() {
  if (windowReplayBound || typeof window === 'undefined') return;
  windowReplayBound = true;
  const onFocus = () => void replayHarnessEvents();
  const onVisible = () => {
    if (document.visibilityState === 'visible') void replayHarnessEvents();
  };
  window.addEventListener('focus', onFocus);
  window.addEventListener('online', onFocus);
  document.addEventListener('visibilitychange', onVisible);
  windowReplayCleanup = () => {
    window.removeEventListener('focus', onFocus);
    window.removeEventListener('online', onFocus);
    document.removeEventListener('visibilitychange', onVisible);
  };
}

/**
 * One subscription, isolated: a rejected `listen()` must not abort the rest of
 * the table, so failures are reported instead of swallowed.
 */
async function subscribe<T>(busName: string, onPayload: (payload: T) => void): Promise<void> {
  if (!getTransport().isAvailable()) return;
  try {
    unlistenFns.push(await listen<T>(busName, onPayload));
  } catch (err) {
    console.error('[bridge] listen failed', busName, err);
  }
}

/**
 * Register the persistent Tauri listeners once. Safe to call multiple times.
 * No-ops outside Tauri (tests / web dev).
 */
export async function initHarnessBridge(): Promise<void> {
  if (initialized) return;
  initialized = true;

  // Buffer live events until the durable replay has filled the gap between the
  // persisted cursor and "now". Without this, a live event can advance the
  // cursor past older events that replay has not delivered yet.
  replaying = true;
  try {
    for (const bus of BRIDGE_EVENTS) {
      await subscribe<StreamEvent & Record<string, unknown>>(bus, (payload) => {
        // `agent-stream:*` events already carry the `{type: ...}` envelope.
        if (typeof payload === 'object' && payload !== null && 'type' in payload) {
          bufferOrDeliver(bus, payload);
          return;
        }
        // Bare primitives (e.g. `indexing-error` strings) forward as-is.
        if (typeof payload !== 'object' || payload === null) {
          bufferOrDeliver(bus, payload);
          return;
        }
        const extra = (payload ?? {}) as Record<string, unknown>;
        bufferOrDeliver(bus, { name: bus, payload, ...extra });
      });
    }

    for (const bus of SESSION_EVENTS) {
      await subscribe<Record<string, unknown>>(bus, (payload) => {
        const extra = typeof payload === 'object' && payload !== null ? (payload as Record<string, unknown>) : {};
        bufferOrDeliver(bus, { name: bus, payload, ...extra });
      });
    }

    await fetchReplay();
  } finally {
    replaying = false;
    const buffered = replayBuffer.sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
    replayBuffer = [];
    for (const item of buffered) deliver(item.bus, item.payload);
  }

  bindWindowReplay();
}

/** Tear down the bridge (used by tests). */
export function destroyHarnessBridge(): void {
  for (const unlisten of unlistenFns) {
    unlisten();
  }
  unlistenFns = [];
  windowReplayCleanup?.();
  windowReplayCleanup = null;
  windowReplayBound = false;
  replaying = false;
  replayBuffer = [];
  initialized = false;
}

/** Import-and-forget initializer for app entry points. */
export function ensureHarnessBridge(): void {
  void initHarnessBridge();
}
