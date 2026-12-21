/**
 * Pure restart-policy constants/helpers for the LSP auto-restart state machine
 * (see lspClient.ts). Kept free of imports so the backoff rules are unit-
 * testable without mocking Tauri/Monaco.
 */

/** Backoff schedule for auto-restart attempts, indexed by attempts already made. */
export const LSP_RESTART_DELAYS_MS: readonly number[] = [1500, 4000];

/** How long a server must stay up before the attempt counter/burst flags reset. */
export const LSP_RESTART_STABLE_RESET_MS = 60_000;

/**
 * Delay before restart attempt number `attemptsSoFar + 1`, or null when the
 * retry budget is exhausted (caller should surface a permanent failure).
 */
export function nextRestartDelayMs(attemptsSoFar: number): number | null {
  if (attemptsSoFar < 0 || attemptsSoFar >= LSP_RESTART_DELAYS_MS.length) return null;
  return LSP_RESTART_DELAYS_MS[attemptsSoFar];
}
