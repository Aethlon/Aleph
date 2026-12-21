/**
 * `buildProjectContext` is the one caller of `executeSubAgentDag`, so it is the
 * adapter whose contract has to survive the retirement of the frontend loop:
 * it still hands one task per file to the orchestrator, still reads
 * `success`/`output` back, and still persists the cache under
 * `__haru_context_cache__`.
 *
 * The orchestrator is mocked here on purpose - its own tests pin what it does
 * with a task - so this file fails only if the call-site adapter changes shape.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { SubAgentTask } from '../agent/subagent/types';

const invokeMock = vi.fn();
const executeSubAgentDagMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock('../agent/subagent/orchestrator', () => ({
  executeSubAgentDag: (...args: unknown[]) => executeSubAgentDagMock(...args),
}));

import { buildProjectContext } from '../contextCache';

beforeEach(() => {
  invokeMock.mockReset();
  executeSubAgentDagMock.mockReset();
});

describe('contextCache sub-agent adapter', () => {
  it('keeps its public contract: tasks in, successful outputs persisted', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'agent_find_files') return ['src/a.ts', 'src/b.ts'];
      return null;
    });
    executeSubAgentDagMock.mockResolvedValue([
      {
        taskId: 'ctx-src_a_ts',
        success: true,
        output: 'export function a() {}\nimport x from "y";',
        summary: '',
        findings: [],
        modifiedFiles: [],
        tokensUsed: 0,
        turnsUsed: 1,
        timeMs: 1,
      },
      {
        taskId: 'ctx-src_b_ts',
        success: false,
        output: 'failed',
        summary: '',
        findings: [],
        modifiedFiles: [],
        tokensUsed: 0,
        turnsUsed: 1,
        timeMs: 1,
        error: 'boom',
      },
    ]);

    const result = await buildProjectContext('C:/proj');

    // Unchanged return shape.
    expect(result).toEqual({ filesAnalyzed: 1, note: 'Stored context for 1 files in memory.' });

    // One DAG run for the batch, with the same task inputs as before.
    expect(executeSubAgentDagMock).toHaveBeenCalledTimes(1);
    const [tasks, root, parentMsgId] = executeSubAgentDagMock.mock.calls[0] as [
      SubAgentTask[],
      string,
      number,
    ];
    expect(root).toBe('C:/proj');
    expect(parentMsgId).toBe(0);
    expect(tasks).toHaveLength(2);
    expect(tasks[0]).toMatchObject({
      id: 'ctx-src_a_ts',
      targetFiles: ['src/a.ts'],
      kind: 'read',
      maxTurns: 5,
      timeoutMs: 60_000,
      parentSessionId: 'context-cache',
    });
    expect(tasks[0].description).toContain('Read and summarize src/a.ts');

    // Only the successful task contributed an entry, with the parsed fields.
    const save = invokeMock.mock.calls.find((call) => call[0] === 'save_memory_item');
    expect(save?.[1]).toMatchObject({ dir: 'C:/proj', key: '__haru_context_cache__' });
    const cache = JSON.parse((save?.[1] as { value: string }).value);
    expect(Object.keys(cache.entries)).toEqual(['src/a.ts']);
    expect(cache.entries['src/a.ts']).toMatchObject({
      path: 'src/a.ts',
      exports: ['a'],
      imports: ['y'],
    });
  });

  it('returns early when there is nothing to analyze', async () => {
    invokeMock.mockResolvedValue([]);

    const result = await buildProjectContext('C:/proj');

    expect(result).toEqual({ filesAnalyzed: 0, note: 'No files found to analyze.' });
    expect(executeSubAgentDagMock).not.toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalledWith('save_memory_item', expect.anything());
  });
});
