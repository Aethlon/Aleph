import { supervisionBoard, type SupervisionBoard } from '../../lib/api/supervision';
import { globalEventBus } from '../../lib/agent/stream/event-bus';

/**
 * One shared, debounced supervision-board snapshot for transcript delegation
 * disclosures.
 *
 * A swarm can dispatch 100 workers and publish hundreds of `supervision.*`
 * notifications. Reloading the full board per mounted group per notification
 * would storm the backend, so every disclosure subscribes here instead:
 * - one fetch is shared by all mounted groups;
 * - bursts of notifications coalesce into a single trailing reload;
 * - only one fetch is in flight at a time, with at most one queued follow-up.
 *
 * The snapshot lives only while something is subscribed, so a remount (or a
 * new test) always starts from a fresh read rather than a stale board.
 */

const REFRESH_DEBOUNCE_MS = 150;

const BOARD_EVENTS = [
  'supervision.task',
  'supervision.dispatch',
  'supervision.message',
  'supervision.gate',
  'session.subagent.started',
  'session.subagent.ended',
  'session.subagent.failed',
] as const;

let snapshot: SupervisionBoard | null = null;
let inflight = false;
let queued = false;
let timer: ReturnType<typeof setTimeout> | null = null;
let generation = 0;
const listeners = new Set<() => void>();
let offs: Array<() => void> = [];

function emit() {
  for (const listener of listeners) listener();
}

function loadNow(fromEvent = false) {
  if (inflight) {
    // A subscribe during an in-flight fetch shares its fresh result; an event
    // during one asks for a follow-up reload so the notification is not lost.
    if (fromEvent) queued = true;
    return;
  }
  inflight = true;
  const gen = generation;
  Promise.resolve()
    .then(() => supervisionBoard())
    .then((board) => {
      if (gen !== generation) return;
      snapshot = board;
      emit();
    })
    .catch(() => {
      /* No Tauri bridge (web/test) or an older backend. */
    })
    .finally(() => {
      inflight = false;
      if (gen !== generation) {
        // The subscriber that started this fetch went away; a newer one may
        // already be waiting on it.
        if (queued && listeners.size > 0) {
          queued = false;
          scheduleReload();
        }
        return;
      }
      if (queued) {
        queued = false;
        scheduleReload();
      }
    });
}

function scheduleReload() {
  if (typeof window === 'undefined') {
    loadNow(true);
    return;
  }
  if (timer !== null) return; // trailing debounce: a burst schedules one reload
  timer = window.setTimeout(() => {
    timer = null;
    loadNow(true);
  }, REFRESH_DEBOUNCE_MS);
}

export function getSupervisionBoardSnapshot(): SupervisionBoard | null {
  return snapshot;
}

export function subscribeSupervisionBoard(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    generation += 1;
    offs = BOARD_EVENTS.map((name) => globalEventBus.on(name, scheduleReload));
    loadNow();
  }
  return () => {
    if (!listeners.delete(listener)) return;
    if (listeners.size > 0) return;
    generation += 1;
    for (const off of offs) off();
    offs = [];
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    queued = false;
    snapshot = null;
  };
}
