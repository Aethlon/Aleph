import { describe, expect, it } from 'vitest';
import { runDuration, runStatusTone, shortRunId } from '../runs';
import type { DurableRun } from '../../../lib/api/runs';

function run(over: Partial<DurableRun> = {}): DurableRun {
  return {
    id: 'run-1234567890',
    thread_id: 't1',
    project_dir: '/repo',
    worktree: null,
    worktree_branch: null,
    status: 'completed',
    mode: 'build',
    intent: 'do the thing',
    summary: null,
    error: null,
    started_at_ms: 1_000,
    ended_at_ms: 66_000,
    turns_used: 2,
    tokens_used: 10,
    item_count: 3,
    updated_at_ms: 66_000,
    ...over,
  };
}

describe('run presentation helpers', () => {
  it('maps statuses to stable tones', () => {
    expect(runStatusTone('running')).toBe('var(--accent)');
    expect(runStatusTone('completed')).toBe('var(--success)');
    expect(runStatusTone('failed')).toBe('var(--error)');
    expect(runStatusTone('interrupted')).toBe('var(--warning)');
    expect(runStatusTone('aborted')).toBe('var(--warning)');
    expect(runStatusTone('unknown')).toBe('var(--text-dim)');
  });

  it('shortens a session id without changing short ones', () => {
    expect(shortRunId('run-1234567890')).toBe('run-1234');
    expect(shortRunId('short')).toBe('short');
  });

  it('formats a finished duration and keeps a live one moving', () => {
    expect(runDuration(run())).toBe('1m 5s');
    expect(runDuration(run({ ended_at_ms: 3_601_000 }))).toBe('1h 0m');
    expect(runDuration(run({ ended_at_ms: null, started_at_ms: Date.now() }))).toMatch(/^\d+s$/);
  });
});
