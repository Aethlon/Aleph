import { describe, expect, it } from 'vitest';
import {
  isExecutionLedger,
  withExecutionLedger,
  type DurableRun,
  type ExecutionLedger,
} from '../runs';

function ledger(over: Partial<ExecutionLedger> = {}): ExecutionLedger {
  return {
    requirement_revision: 1,
    strategy_revision: 2,
    environment_revision: 3,
    evidence_revision: 4,
    tasks: [
      { id: 't1', title: 'wire the panel', status: 'open', evidence_count: 2, failure_count: 0 },
      { id: 't2', title: 'verify the event', status: 'accepted', evidence_count: 1, failure_count: 1 },
    ],
    ...over,
  };
}

function run(over: Partial<DurableRun> = {}): DurableRun {
  return {
    id: 's1',
    thread_id: 't1',
    project_dir: 'C:/work',
    worktree: null,
    worktree_branch: null,
    status: 'completed',
    mode: null,
    intent: 'do the thing',
    summary: null,
    error: null,
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 1,
    tokens_used: 10,
    item_count: 0,
    updated_at_ms: 2_000,
    ...over,
  };
}

describe('execution ledger projection', () => {
  it('accepts only the bounded projection', () => {
    expect(isExecutionLedger(ledger())).toBe(true);
    expect(isExecutionLedger(null)).toBe(false);
    expect(isExecutionLedger({ ...ledger(), requirement_revision: '1' })).toBe(false);
    expect(isExecutionLedger({ ...ledger(), tasks: [{ id: 't1' }] })).toBe(false);
    expect(isExecutionLedger({ ...ledger(), tasks: 'nope' })).toBe(false);
  });

  it('patches only the run the event names', () => {
    const runs = [run({ id: 's1' }), run({ id: 's2' })];
    const next = withExecutionLedger(runs, {
      session_id: 's2',
      timestamp: 1,
      execution_ledger: ledger(),
    });
    expect(next[0]).toBe(runs[0]);
    expect(next[1].execution_ledger).toEqual(ledger());
  });

  it('ignores an unknown run or a malformed payload without refetching', () => {
    const runs = [run({ id: 's1' })];
    expect(
      withExecutionLedger(runs, { session_id: 'other', timestamp: 1, execution_ledger: ledger() }),
    ).toBe(runs);
    expect(
      withExecutionLedger(runs, {
        session_id: 's1',
        timestamp: 1,
        execution_ledger: { ...ledger(), tasks: null } as unknown as ExecutionLedger,
      }),
    ).toBe(runs);
  });
});
