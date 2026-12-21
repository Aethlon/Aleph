/**
 * The Agents console keeps runs and DAGs for the whole session. These caps are
 * what stop that list from growing with every task ever run, while a live row
 * is never evicted just because lots of finished ones came after it.
 */
import { describe, expect, it } from 'vitest';
import {
  AGENT_DAG_HISTORY_CAP,
  AGENT_RUN_HISTORY_CAP,
  mergeFreshRuns,
  pruneAgentDags,
  pruneAgentRuns,
  type AgentRun,
  type DagRecord,
} from '../agentRunStore';

function run(id: string, status: AgentRun['status']): AgentRun {
  return {
    id,
    dir: 'C:/project',
    projectName: 'Project',
    goal: id,
    kind: 'research',
    status,
    turnsUsed: 0,
    timeMs: 0,
    startedAt: 0,
    source: 'spawn',
  };
}

function dag(id: string, status: DagRecord['status']): DagRecord {
  return {
    dagId: id,
    dir: 'C:/project',
    projectName: 'Project',
    goal: id,
    status,
    taskCount: 0,
    stage: 0,
    startedAt: 0,
    tasks: {},
  };
}

describe('agent run store bounds', () => {
  it('keeps the array identity when under the cap', () => {
    const runs = [run('a', 'completed'), run('b', 'running')];
    expect(pruneAgentRuns(runs)).toBe(runs);
  });

  it('evicts the oldest finished runs but keeps every live one', () => {
    const finished = Array.from({ length: AGENT_RUN_HISTORY_CAP + 5 }, (_, i) =>
      run(`done-${i}`, 'completed'),
    );
    const runs = [run('live', 'running'), ...finished];
    const pruned = pruneAgentRuns(runs);
    expect(pruned).toHaveLength(AGENT_RUN_HISTORY_CAP + 1);
    expect(pruned[0].id).toBe('live');
    expect(pruned.some((r) => r.id === 'done-0')).toBe(false);
    expect(pruned.some((r) => r.id === `done-${AGENT_RUN_HISTORY_CAP + 4}`)).toBe(true);
  });

  it('treats pending and retrying as live', () => {
    const runs = [
      run('pending', 'pending'),
      run('retrying', 'retrying'),
      ...Array.from({ length: AGENT_RUN_HISTORY_CAP + 1 }, (_, i) => run(`done-${i}`, 'failed')),
    ];
    const pruned = pruneAgentRuns(runs);
    expect(pruned.map((r) => r.id)).toContain('pending');
    expect(pruned.map((r) => r.id)).toContain('retrying');
  });

  it('a cap of zero is clearFinished', () => {
    const runs = [run('live', 'running'), run('done', 'completed')];
    expect(pruneAgentRuns(runs, 0).map((r) => r.id)).toEqual(['live']);
  });

  it('does not duplicate rows when two refreshes overlap', () => {
    const existing = [run('a', 'running')];
    const fresh = [run('a', 'running'), run('b', 'completed')];
    expect(mergeFreshRuns(existing, fresh).map((r) => r.id)).toEqual(['b', 'a']);
  });

  it('keeps the array identity when every fresh row is known', () => {
    const existing = [run('a', 'running')];
    expect(mergeFreshRuns(existing, [run('a', 'running')])).toBe(existing);
  });

  it('bounds DAGs the same way', () => {
    const dags = [
      dag('running', 'running'),
      ...Array.from({ length: AGENT_DAG_HISTORY_CAP + 3 }, (_, i) => dag(`done-${i}`, 'completed')),
    ];
    const pruned = pruneAgentDags(dags);
    expect(pruned).toHaveLength(AGENT_DAG_HISTORY_CAP + 1);
    expect(pruned[0].dagId).toBe('running');
    expect(pruned.some((d) => d.dagId === 'done-0')).toBe(false);
  });
});
