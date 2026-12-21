/**
 * The frontend sub-agent loop is retired: every task is delegated to the Rust
 * runner (`swarm_run_sub_agent`), which owns the model turns, tool execution,
 * context bundle and memory commit. These tests pin that contract:
 *
 *   1. one spawn per task, and no local model/tool command is ever invoked;
 *   2. the persisted backend result is mapped onto the frontend shape the
 *      callers (contextCache) consume;
 *   3. failures - a rejected spawn, a failed run, a terminal record with no
 *      result - come back as failed task results, not as exceptions;
 *   4. abort asks the backend to cancel instead of pretending the local loop
 *      stopped.
 *
 * `@tauri-apps/api/core` is mocked, which is also what the transport facade
 * re-exports (vite aliases the specifier to `shim-core.ts`), so the real
 * `lib/api/swarm.ts` wrappers run and the assertions are on real command names
 * and argument shapes.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { executeSubAgentDag } from '../orchestrator';
import type { SubAgentTask } from '../types';

const invokeMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

// The runner names the configured provider explicitly so the backend does not
// resolve a different default row. `profile` is the only store state it reads.
vi.mock('../../../../store', () => ({
  useStore: { getState: () => ({ profile: { aiEditApiProvider: 'openai' } }) },
}));

function task(overrides: Partial<SubAgentTask> = {}): SubAgentTask {
  return {
    id: 't1',
    description: 'find where session resume is handled',
    targetFiles: ['src/auth/session.rs'],
    kind: 'research',
    parentSessionId: 'p1',
    ...overrides,
  };
}

/** The row `swarm_get_sub_agent_task` returns. */
function record(result: Record<string, unknown> | null, status = 'Completed') {
  return {
    sub_agent_id: 'sub-1',
    parent_session_id: 'p1',
    goal_description: 'find where session resume is handled',
    kind: 'research',
    status,
    target_files: ['src/auth/session.rs'],
    result,
    turns_used: 4,
    max_turns: 20,
    depth: 0,
    created_at_ms: 1,
  };
}

/** The `SubAgentResult` shape `swarm_get_sub_agent_task` persists. */
function backendResult(overrides: Record<string, unknown> = {}) {
  return {
    success: true,
    output: 'the answer',
    summary: 'short',
    findings: [],
    modified_files: [],
    turns_used: 4,
    time_ms: 2500,
    tokens_used: 1234,
    ...overrides,
  };
}

function mockBackend(opts: { record?: unknown; spawnError?: unknown } = {}) {
  invokeMock.mockImplementation(async (cmd: string) => {
    if (cmd === 'swarm_run_sub_agent') {
      if (opts.spawnError) throw opts.spawnError;
      return {
        sub_agent_id: 'sub-1',
        parent_session_id: 'p1',
        goal: 'find where session resume is handled',
        kind: 'research',
        target_files: ['src/auth/session.rs'],
        status: 'Running',
        dir: 'C:/proj',
      };
    }
    if (cmd === 'swarm_get_sub_agent_task') {
      return opts.record ?? record(backendResult());
    }
    return null;
  });
}

function commands(): string[] {
  return invokeMock.mock.calls.map((call) => call[0] as string);
}

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('sub-agent execution is delegated to the Rust runner', () => {
  it('starts exactly one Rust run and executes nothing locally', async () => {
    mockBackend();
    await executeSubAgentDag([task()], 'C:/proj', 0);

    expect(commands().filter((c) => c === 'swarm_run_sub_agent')).toHaveLength(1);
    // The only other command is reading the persisted record - no model turn,
    // no file read, no tool dispatch happens in the frontend any more.
    expect(new Set(commands())).toEqual(
      new Set(['swarm_run_sub_agent', 'swarm_get_sub_agent_task']),
    );
  });

  it('passes the task through to the runner', async () => {
    mockBackend();
    await executeSubAgentDag([task({ maxTurns: 7, timeoutMs: 5000, model: 'm1' })], 'C:/proj', 42);

    const spawn = invokeMock.mock.calls.find((call) => call[0] === 'swarm_run_sub_agent');
    expect(spawn?.[1]).toMatchObject({
      dir: 'C:/proj',
      parentSessionId: 'p1',
      goal: 'find where session resume is handled',
      kind: 'research',
      targetFiles: ['src/auth/session.rs'],
      provider: 'openai',
      maxTurns: 7,
      timeoutMs: 5000,
      model: 'm1',
    });
  });

  it('runs every task in a stage through the runner', async () => {
    mockBackend();
    const results = await executeSubAgentDag([task({ id: 'a' }), task({ id: 'b' })], 'C:/proj', 0);

    expect(results.map((r) => r.taskId).sort()).toEqual(['a', 'b']);
    expect(commands().filter((c) => c === 'swarm_run_sub_agent')).toHaveLength(2);
  });

  it('maps the persisted backend result onto SubAgentResult', async () => {
    mockBackend({
      record: record(
        backendResult({
          findings: [
            { finding_type: 'symbol', description: 'resume lives in session.rs', file: 'src/auth/session.rs', details: 'fn resume' },
            { finding_type: '', description: 'no type' },
          ],
          modified_files: ['src/auth/session.rs'],
          error: 'partial',
        }),
      ),
    });

    const [result] = await executeSubAgentDag([task()], 'C:/proj', 0);

    expect(result).toEqual({
      taskId: 't1',
      success: true,
      output: 'the answer',
      summary: 'short',
      findings: [
        { type: 'symbol', description: 'resume lives in session.rs', file: 'src/auth/session.rs', details: 'fn resume' },
        { type: 'finding', description: 'no type', file: undefined, details: undefined },
      ],
      modifiedFiles: ['src/auth/session.rs'],
      tokensUsed: 1234,
      turnsUsed: 4,
      timeMs: 2500,
      error: 'partial',
    });
  });

  it('propagates a failed backend run', async () => {
    mockBackend({
      record: record(backendResult({ success: false, output: '', error: 'provider 401' }), 'Failed'),
    });

    const [result] = await executeSubAgentDag([task()], 'C:/proj', 0);

    expect(result.success).toBe(false);
    expect(result.error).toBe('provider 401');
  });

  it('propagates a spawn rejection as a failed task result', async () => {
    mockBackend({ spawnError: new Error('backend down') });

    const [result] = await executeSubAgentDag([task()], 'C:/proj', 0);

    expect(result.success).toBe(false);
    expect(result.error).toBe('backend down');
  });

  it('fails when a terminal record carries no result', async () => {
    mockBackend({ record: record(null, 'Failed') });

    const [result] = await executeSubAgentDag([task()], 'C:/proj', 0);

    expect(result.success).toBe(false);
    expect(result.error).toBe('Sub-agent finished without a result');
  });
});

describe('cancellation', () => {
  it('asks the backend to cancel when the caller aborts mid-run', async () => {
    const controller = new AbortController();
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'swarm_run_sub_agent') {
        return {
          sub_agent_id: 'sub-9',
          parent_session_id: 'p1',
          goal: 'g',
          kind: 'research',
          target_files: [],
          status: 'Running',
          dir: 'C:/proj',
        };
      }
      if (cmd === 'swarm_get_sub_agent_task') {
        controller.abort(); // arrives while the run is still going
        return record(null, 'Running');
      }
      if (cmd === 'swarm_cancel_sub_agent') return true;
      return null;
    });

    const [result] = await executeSubAgentDag([task()], 'C:/proj', 0, controller.signal);

    expect(result.error).toBe('Cancelled');
    expect(invokeMock).toHaveBeenCalledWith('swarm_cancel_sub_agent', { subAgentId: 'sub-9' });
    expect(commands()).toEqual([
      'swarm_run_sub_agent',
      'swarm_get_sub_agent_task',
      'swarm_cancel_sub_agent',
    ]);
  });

  it('does not start a run when the signal is already aborted', async () => {
    const controller = new AbortController();
    controller.abort();

    const results = await executeSubAgentDag([task()], 'C:/proj', 0, controller.signal);

    expect(results).toEqual([]);
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
