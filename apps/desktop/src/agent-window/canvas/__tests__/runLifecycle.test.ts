import { describe, expect, it } from 'vitest';
import type { HarnessTaskSection } from '../../../lib/api/harness';
import {
  buildRunStatusRows,
  classifyRunOutcome,
  runStatusReason,
  safeFailureReason,
  worseRunOutcome,
  type LiveRunStatus,
} from '../runLifecycle';

function section(over: Partial<HarnessTaskSection> = {}): HarnessTaskSection {
  return {
    task_seq: 1,
    session_id: 's1',
    thread_id: 't1',
    goal: 'Fix the parser',
    status: 'completed',
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 2,
    files_changed: [],
    messages: [],
    ...over,
  };
}

describe('run status rows', () => {
  it('maps the backend vocabulary that is terminal', () => {
    expect(classifyRunOutcome('completed')).toBe('completed');
    expect(classifyRunOutcome('done')).toBe('completed');
    expect(classifyRunOutcome('failed', 'The provider returned 500')).toBe('failed');
    expect(classifyRunOutcome('failed', 'Session aborted by user.')).toBe('stopped');
    expect(classifyRunOutcome('stopped')).toBe('stopped');
    expect(classifyRunOutcome('aborted')).toBe('stopped');
    expect(classifyRunOutcome('cancelled')).toBe('stopped');
    expect(classifyRunOutcome('interrupted')).toBe('interrupted');
    // A completed row that carries a stop phrase is still a stop.
    expect(classifyRunOutcome('completed', 'Session aborted by user.')).toBe('stopped');
    // Resumable and in-flight values are not terminal lifecycle rows.
    expect(classifyRunOutcome('running')).toBeNull();
    expect(classifyRunOutcome('review')).toBeNull();
  });

  it('never upgrades a stopped run to completed when a late finish arrives', () => {
    expect(worseRunOutcome('completed', 'stopped')).toBe('stopped');
    expect(worseRunOutcome('stopped', 'completed')).toBe('stopped');
    expect(worseRunOutcome('failed', 'completed')).toBe('failed');
    expect(worseRunOutcome('completed', 'completed')).toBe('completed');

    const live: LiveRunStatus = { sessionId: 's1', outcome: 'completed', ts: 2_100 };
    const rows = buildRunStatusRows(
      [section({ status: 'aborted', error: 'Session aborted by user.' })],
      [live],
    );
    expect(rows).toHaveLength(1);
    expect(rows[0].outcome).toBe('stopped');
    expect(rows[0].label).toBe('Run stopped');
  });

  it('uses safe known failure categories instead of raw provider or command text', () => {
    const auth = safeFailureReason('401 unauthorized: api_key=sk-live-1234567890abcdef');
    expect(auth).toMatch(/credential|key/i);
    expect(auth).not.toContain('sk-live');

    const command = safeFailureReason('Command failed: npm test\nraw stdout body');
    expect(command).toBe('The run ended with an error.');
    expect(command).not.toContain('npm test');
    expect(command).not.toContain('stdout');

    expect(safeFailureReason('Verification failed: 3 tests')).toBe('Checks failed.');
  });

  it('shows no invented reason for an authoritative interruption', () => {
    expect(runStatusReason('interrupted', 'something unknown')).toBeUndefined();
    expect(runStatusReason('stopped')).toBeUndefined();
    expect(runStatusReason('failed', undefined)).toBe('The run ended with an error.');
  });

  it('builds a completed, failed, stopped and interrupted row without duplicates', () => {
    const rows = buildRunStatusRows([
      section({ session_id: 'done', task_seq: 1 }),
      section({ session_id: 'bad', task_seq: 2, status: 'failed', error: 'Provider failed' }),
      section({
        session_id: 'stopped',
        task_seq: 3,
        status: 'aborted',
        error: 'Session aborted by user.',
      }),
      section({ session_id: 'lost', task_seq: 4, status: 'interrupted' }),
    ]);

    expect(rows.map((row) => [row.sessionId, row.outcome])).toEqual([
      ['done', 'completed'],
      ['bad', 'failed'],
      ['stopped', 'stopped'],
      ['lost', 'interrupted'],
    ]);
    expect(rows.find((row) => row.sessionId === 'stopped')?.reason).toBe('Stopped by you.');
    expect(rows.find((row) => row.sessionId === 'lost')?.reason).toBeUndefined();
  });

  it('keeps an unstamped running section silent', () => {
    const running = section({ status: 'running', ended_at_ms: null });
    expect(buildRunStatusRows([running])).toEqual([]);
    // No context can turn that guess back on.
    expect(buildRunStatusRows([running], [])).toEqual([]);
  });

  it('shows an authoritative interrupted status', () => {
    expect(
      buildRunStatusRows([section({ status: 'interrupted', ended_at_ms: null })]).map(
        (row) => row.outcome,
      ),
    ).toEqual(['interrupted']);
  });

  it('replaces a live row with the durable terminal row instead of adding one', () => {
    const live: LiveRunStatus = {
      sessionId: 's1',
      outcome: 'completed',
      ts: 2_100,
    };
    const duringReload = buildRunStatusRows(
      [section({ status: 'running', ended_at_ms: null })],
      [live],
    );
    expect(duringReload).toHaveLength(1);
    expect(duringReload[0].outcome).toBe('completed');

    const afterReload = buildRunStatusRows([section()], [live]);
    expect(afterReload).toHaveLength(1);
    expect(afterReload[0].outcome).toBe('completed');
  });
});
