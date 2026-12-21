import { describe, it, expect } from 'vitest';
import {
  LSP_RESTART_DELAYS_MS,
  LSP_RESTART_STABLE_RESET_MS,
  nextRestartDelayMs,
} from '../restartPolicy';

describe('nextRestartDelayMs - auto-restart backoff state machine', () => {
  it('returns the scheduled backoff for the first two attempts', () => {
    expect(nextRestartDelayMs(0)).toBe(1500);
    expect(nextRestartDelayMs(1)).toBe(4000);
  });

  it('allows exactly MAX_ATTEMPTS (2) restarts before giving up', () => {
    const attempts = [0, 1, 2, 3, 10];
    const results = attempts.map(nextRestartDelayMs);
    expect(results[0]).not.toBeNull();
    expect(results[1]).not.toBeNull();
    expect(results.slice(2)).toEqual([null, null, null]);
    expect(LSP_RESTART_DELAYS_MS).toHaveLength(2);
  });

  it('rejects negative attempt counters defensively', () => {
    expect(nextRestartDelayMs(-1)).toBeNull();
  });

  it('uses escalating delays (second wait longer than first)', () => {
    expect(nextRestartDelayMs(1)!).toBeGreaterThan(nextRestartDelayMs(0)!);
  });

  it('stable-running reset window is 60 seconds', () => {
    expect(LSP_RESTART_STABLE_RESET_MS).toBe(60_000);
  });
});
