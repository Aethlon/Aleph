import { useCallback, useSyncExternalStore } from 'react';

/**
 * One shared 1s ticker for every countdown on the page.
 *
 * Each subscriber registers its deadline; the interval only exists while at
 * least one deadline is still in the future and stops itself on the tick that
 * passes the last one. That is what keeps a retry countdown from leaving a
 * timer behind after the run settles.
 */
type TickListener = () => void;

const waiters = new Map<TickListener, number>();
let ticker: number | null = null;
let tickNow = 0;

function stopTicker() {
  if (ticker === null) return;
  window.clearInterval(ticker);
  ticker = null;
  tickNow = 0;
}

function tick() {
  tickNow = Date.now();
  for (const listener of waiters.keys()) listener();
  let active = false;
  for (const deadline of waiters.values()) {
    if (deadline > tickNow) {
      active = true;
      break;
    }
  }
  if (!active) stopTicker();
}

function startTicker() {
  if (ticker !== null) return;
  tickNow = Date.now();
  ticker = window.setInterval(tick, 1_000);
}

function subscribeTick(listener: TickListener, deadline: number): () => void {
  waiters.set(listener, deadline);
  // Refresh the snapshot at subscription time so a new countdown never reads a
  // stale clock left by the previous one.
  tickNow = Date.now();
  if (deadline > tickNow) startTicker();
  return () => {
    waiters.delete(listener);
    if (waiters.size === 0) stopTicker();
  };
}

function getTickSnapshot(): number {
  return tickNow;
}

/**
 * Whole seconds left until `waitUntil`, or `null` when the source carried no
 * deadline (never invent a timer). Clamped at 0.
 */
export function useCountdownSeconds(waitUntil: number | undefined): number | null {
  const subscribe = useCallback(
    (listener: TickListener) => subscribeTick(listener, waitUntil ?? 0),
    [waitUntil],
  );
  const now = useSyncExternalStore(subscribe, getTickSnapshot, getTickSnapshot);
  if (waitUntil === undefined || !Number.isFinite(waitUntil)) return null;
  const reference = now > 0 ? now : Date.now();
  return Math.max(0, Math.ceil((waitUntil - reference) / 1_000));
}

/** Test-only: drop every waiter and the shared interval. */
export function resetCountdownTickerForTests() {
  waiters.clear();
  stopTicker();
  tickNow = 0;
}
