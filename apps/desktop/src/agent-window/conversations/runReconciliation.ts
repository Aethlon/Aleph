import { useCallback, useEffect, useRef, useState } from 'react';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import {
  reconcileRunState,
  type RunReconcileSnapshot,
} from './useConversations';

export type RunReconcilePhase = 'idle' | 'checking' | 'live' | 'queued' | 'stale' | 'unknown';

export interface RunReconciliation {
  phase: RunReconcilePhase;
  checking: boolean;
  lastCheckedAt: number | null;
  error: string | null;
  checkNow: () => Promise<void>;
}

const UNKNOWN_BACKOFF_MS = [2_000, 4_000, 8_000, 15_000, 30_000];

/**
 * Run-lifecycle events that can invalidate a reconciliation verdict. The
 * bridge re-emits durable events after a reconnect, so a `finish` missed while
 * the window was suspended arrives here as a replay - no timer needed.
 */
const RUN_RECHECK_EVENTS = [
  'session.step.started',
  'session.step.ended',
  'session.text.ended',
  'session.finish',
  'session.error',
  'session.plan.awaiting',
  'agent-stream:queued',
  'agent-stream:queued_started',
  'agent-stream:queued_failed',
  'agent-stream:queued_cancelled',
  'agent-stream:queue_full',
] as const;

/** Debounce for event-driven re-checks, so a burst of events reads once. */
const EVENT_RECHECK_MS = 250;

function errorText(cause: unknown): string {
  if (cause instanceof Error) return cause.message;
  if (typeof cause === 'string') return cause;
  return 'The run status could not be verified.';
}

function phaseFor(snapshot: RunReconcileSnapshot, threadId: string): RunReconcilePhase {
  if (snapshot.liveThreadIds.has(threadId)) return 'live';
  if (snapshot.queuedThreadIds.has(threadId)) return 'queued';
  return 'stale';
}

/**
 * Bounded recovery for a visibly streaming thread.
 *
 * The event bus is the fast path, but a dropped `session.finish` (or a cached
 * `running` row restored after reconnect) must never leave the composer in Steer
 * mode forever. While `active` is true this checks the authoritative session
 * list + queue:
 *   - immediately on mount / focus / visibility / online,
 *   - again when a run-lifecycle event arrives (the bridge replays durable
 *     events after a reconnect, so a missed finish re-checks here too),
 *   - with backoff when the check itself fails,
 *   - and it stops as soon as the thread is proven terminal (the parent flips
 *     `active` off after the store update).
 *
 * There is deliberately no fixed interval: nothing is streaming means no timer,
 * and a quiet live run is re-checked by events or a wake, not by polling.
 *
 * It never starts a queued run; the queue is surfaced instead.
 */
export function useRunReconciliation(args: {
  active: boolean;
  threadId: string | null | undefined;
  /**
   * Changes when the thread's session set changes (a follow-up started). A
   * stale verdict from the previous run must not stick to the new one, so this
   * restarts the check instead of leaving Steer disabled forever.
   */
  resetKey?: string | number | null;
}): RunReconciliation {
  const { active, threadId, resetKey = null } = args;
  const [phase, setPhase] = useState<RunReconcilePhase>('idle');
  const [checking, setChecking] = useState(false);
  const [lastCheckedAt, setLastCheckedAt] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  const activeRef = useRef(active);
  const threadRef = useRef(threadId);
  const inFlightRef = useRef<Promise<RunReconcileSnapshot> | null>(null);
  const attemptRef = useRef(0);
  const staleChecksRef = useRef(0);
  activeRef.current = active;
  threadRef.current = threadId;

  const runCheck = useCallback(async (): Promise<RunReconcilePhase> => {
    const currentThread = threadRef.current;
    if (!activeRef.current || !currentThread) return 'idle';

    const shared = inFlightRef.current;
    if (shared) {
      try {
        const snapshot = await shared;
        return phaseFor(snapshot, currentThread);
      } catch {
        return 'unknown';
      }
    }

    setChecking(true);
    setError(null);
    const request = reconcileRunState();
    inFlightRef.current = request;
    try {
      const snapshot = await request;
      if (!activeRef.current || !threadRef.current) return 'idle';
      const next = phaseFor(snapshot, threadRef.current);
      attemptRef.current = next === 'live' || next === 'queued' ? 0 : attemptRef.current + 1;
      if (next !== 'stale') staleChecksRef.current = 0;
      setPhase(next);
      setLastCheckedAt(snapshot.at);
      return next;
    } catch (cause) {
      attemptRef.current += 1;
      setPhase('unknown');
      setLastCheckedAt(Date.now());
      setError(errorText(cause));
      return 'unknown';
    } finally {
      inFlightRef.current = null;
      setChecking(false);
    }
  }, []);

  const checkNow = useCallback(async () => {
    attemptRef.current = 0;
    await runCheck();
  }, [runCheck]);

  useEffect(() => {
    let cancelled = false;
    let timer: number | null = null;

    const clear = () => {
      if (timer !== null) window.clearTimeout(timer);
      timer = null;
    };

    if (!active || !threadId) {
      clear();
      attemptRef.current = 0;
      staleChecksRef.current = 0;
      setPhase('idle');
      setChecking(false);
      setError(null);
      return;
    }

    staleChecksRef.current = 0;
    attemptRef.current = 0;

    const schedule = (delay: number) => {
      clear();
      timer = window.setTimeout(() => {
        timer = null;
        if (cancelled) return;
        void runCheck().then((next) => {
          if (cancelled) return;
          // No fixed poll: while the backend still reports a live or queued
          // run, the next check is driven by a session event or a wake.
          if (next === 'unknown') {
            const delayMs = UNKNOWN_BACKOFF_MS[Math.min(attemptRef.current, UNKNOWN_BACKOFF_MS.length - 1)];
            schedule(delayMs);
          } else if (next === 'stale') {
            // A pending row created while the read was in flight is protected
            // by a grace. Give it a couple of short retries before trusting the
            // terminal result; then stop and leave the manual action visible.
            staleChecksRef.current += 1;
            if (staleChecksRef.current <= 3) schedule(1_500);
          }
        });
      }, delay);
    };

    schedule(0);

    // Event-driven re-checks. The subscription outlives individual checks, and
    // a burst of events collapses into one read through the shared timer.
    const offEvents = RUN_RECHECK_EVENTS.map((name) =>
      globalEventBus.on(name, () => schedule(EVENT_RECHECK_MS)),
    );

    const onWake = () => {
      if (document.visibilityState === 'visible') schedule(0);
    };
    window.addEventListener('focus', onWake);
    window.addEventListener('online', onWake);
    document.addEventListener('visibilitychange', onWake);

    return () => {
      cancelled = true;
      clear();
      for (const off of offEvents) off();
      window.removeEventListener('focus', onWake);
      window.removeEventListener('online', onWake);
      document.removeEventListener('visibilitychange', onWake);
    };
  }, [active, resetKey, runCheck, threadId]);

  return { phase, checking, lastCheckedAt, error, checkNow };
}
