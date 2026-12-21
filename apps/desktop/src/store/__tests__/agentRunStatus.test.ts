/**
 * The Agents console and the status bar both read "live" from these helpers.
 * A durable `sub_agent_tasks` row can still say `Running` after the process that
 * owned it is gone; that row is history, not a live worker. Keeping the rule in
 * one place is what stopped a 127-hour-old row from pulsing as "running".
 */
import { describe, expect, it } from 'vitest';
import {
  isConfirmedLiveRun,
  isStaleAgentRun,
  runMatchesProject,
  type AgentRun,
} from '../agentRunStore';

function run(over: Partial<AgentRun>): AgentRun {
  return {
    id: 'run-1',
    dir: 'C:/project',
    projectName: 'Project',
    goal: 'Do the thing',
    kind: 'research',
    status: 'running',
    turnsUsed: 0,
    timeMs: 0,
    startedAt: Date.now(),
    source: 'spawn',
    ...over,
  };
}

describe('agent run liveness', () => {
  it('counts a run this window observed as live', () => {
    expect(isConfirmedLiveRun(run({ source: 'spawn', status: 'running' }))).toBe(true);
    expect(isConfirmedLiveRun(run({ source: 'dag', status: 'pending' }))).toBe(true);
  });

  it('never promotes a durable rehydrated row to live', () => {
    const durable = run({
      source: 'load',
      status: 'running',
      startedAt: Date.now() - 127 * 3_600_000,
    });
    expect(isConfirmedLiveRun(durable)).toBe(false);
    expect(isStaleAgentRun(durable)).toBe(true);
  });

  it('does not call terminal rows live or stale', () => {
    expect(isConfirmedLiveRun(run({ status: 'completed' }))).toBe(false);
    expect(isConfirmedLiveRun(run({ status: 'failed' }))).toBe(false);
    expect(isStaleAgentRun(run({ source: 'load', status: 'completed' }))).toBe(false);
  });

  it('hides rows from another project but keeps event-only rows', () => {
    expect(runMatchesProject('C:/project', 'C:\\project')).toBe(true);
    expect(runMatchesProject('C:/other', 'C:/project')).toBe(false);
    // An event before a durable refresh has no dir yet; it is this session's run.
    expect(runMatchesProject('', 'C:/project')).toBe(true);
    expect(runMatchesProject('C:/other', '')).toBe(true);
  });
});
