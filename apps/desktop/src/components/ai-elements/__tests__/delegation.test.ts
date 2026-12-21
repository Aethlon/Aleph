import { describe, expect, it } from 'vitest';
import {
  SWARM_WORKER_THRESHOLD,
  expandDelegationTools,
  isDelegationSourceTool,
  mergeSwarmBatchSnapshots,
  parseSwarmBatchOutput,
  summarizeDelegation,
  summarizeSwarmCounts,
  swarmSnapshotToWorkers,
} from '../delegation';

function batchItems(count: number, states: string[]) {
  return Array.from({ length: count }, (_, index) => ({
    index,
    id: `item-${index}`,
    title: `Task ${index}`,
    kind: index % 2 === 0 ? 'edit' : 'research',
    state: states[index % states.length],
    attempts: 1,
    task_id: `task-${index}`,
    dispatch_id: `dispatch-${index}`,
    sub_agent_id: `sub-${index}`,
    updated_at_ms: 1000 + index,
  }));
}

function countsOf(states: string[]) {
  const counts = { total: states.length, queued: 0, running: 0, done: 0, failed: 0, cancelled: 0 };
  for (const state of states) {
    if (state === 'queued') counts.queued += 1;
    else if (state === 'running') counts.running += 1;
    else if (state === 'done') counts.done += 1;
    else if (state === 'failed') counts.failed += 1;
    else if (state === 'cancelled') counts.cancelled += 1;
  }
  return counts;
}

function statusSnapshot(key: string, states: string[], extra: Record<string, unknown> = {}) {
  return {
    batch_id: `swarm-${key}`,
    key,
    project_dir: 'C:/project',
    status: states.includes('running') ? 'running' : states.includes('queued') ? 'queued' : 'completed',
    idempotent_replay: false,
    cancelled: false,
    concurrency: 4,
    max_retries: 1,
    created_at_ms: 1000,
    updated_at_ms: 2000,
    counts: countsOf(states),
    items: batchItems(states.length, states),
    ...extra,
  };
}

function resultsSnapshot(key: string, states: string[]) {
  return {
    ...statusSnapshot(key, states),
    items: batchItems(states.length, states).map((item, index) => ({
      ...item,
      summary: item.state === 'done' ? `Finished ${index}` : null,
      error: item.state === 'failed' ? `Worker ${index} failed` : null,
      changed_files: item.state === 'done' ? [`src/file-${index}.ts`] : [],
    })),
  };
}

describe('swarm batch snapshot parsing', () => {
  it('reads the status and results shapes from docs/ALEPH_SWARMS.md', () => {
    const status = parseSwarmBatchOutput(JSON.stringify(statusSnapshot('lint', ['running', 'queued', 'queued'])));
    expect(status).toHaveLength(1);
    expect(status[0].key).toBe('lint');
    expect(status[0].counts).toEqual({ total: 3, queued: 2, running: 1, done: 0, failed: 0, cancelled: 0 });
    expect(status[0].items.map((item) => item.state)).toEqual(['running', 'queued', 'queued']);
    expect(status[0].hasResults).toBe(false);

    const results = parseSwarmBatchOutput(JSON.stringify(resultsSnapshot('lint', ['done', 'failed'])));
    expect(results[0].hasResults).toBe(true);
    expect(results[0].items[0].summary).toBe('Finished 0');
    expect(results[0].items[0].changed_files).toEqual(['src/file-0.ts']);
    expect(results[0].items[1].error).toBe('Worker 1 failed');
  });

  it('unwraps the router output envelope and nested result JSON', () => {
    const raw = JSON.stringify({
      ok: true,
      original_chars: 400,
      output: JSON.stringify(statusSnapshot('wrapped', ['done'])),
      truncated: false,
    });
    const [snapshot] = parseSwarmBatchOutput(raw);
    expect(snapshot.key).toBe('wrapped');
    expect(snapshot.items).toHaveLength(1);

    const nested = JSON.stringify({ output: JSON.stringify(statusSnapshot('nested', ['queued'])) });
    expect(parseSwarmBatchOutput(nested)[0].key).toBe('nested');
  });

  it('extracts snapshots printed inside code_mode output and ignores unrelated JSON', () => {
    const output = [
      'Polling batch…',
      JSON.stringify(statusSnapshot('code', ['running', 'queued'])),
      'Code Mode calls (2)',
      '- [1] swarm_batch ok (12 ms)',
      '- [2] swarm_batch ok (8 ms)',
      JSON.stringify(resultsSnapshot('code', ['done', 'failed'])),
    ].join('\n');
    const snapshots = parseSwarmBatchOutput(output);
    expect(snapshots).toHaveLength(2);
    expect(snapshots[1].items[0].summary).toBe('Finished 0');

    expect(parseSwarmBatchOutput('{"status":"ok","files":["a.ts"]}')).toEqual([]);
    expect(parseSwarmBatchOutput('{"counts":{"total":2}}')).toEqual([]);
  });

  it('does not treat a batch list result as one batch of workers', () => {
    const list = JSON.stringify({
      batches: [{ batch_id: 'swarm-1', key: 'a', status: 'running', counts: countsOf(['running']) }],
    });
    expect(parseSwarmBatchOutput(list)).toEqual([]);
    expect(isDelegationSourceTool({ name: 'swarm_batch', output: list })).toBe(false);
  });

  it('merges status and results snapshots of the same batch, keeping result fields', () => {
    const results = resultsSnapshot('merge', ['done', 'failed']);
    const laterStatus = statusSnapshot('merge', ['done', 'failed']);
    const merged = mergeSwarmBatchSnapshots([
      parseSwarmBatchOutput(JSON.stringify(statusSnapshot('merge', ['running', 'running'])))[0],
      parseSwarmBatchOutput(JSON.stringify(results))[0],
      parseSwarmBatchOutput(JSON.stringify(laterStatus))[0],
    ]);
    expect(merged?.items).toHaveLength(2);
    expect(merged?.items[0].state).toBe('done');
    expect(merged?.items[0].summary).toBe('Finished 0');
    expect(merged?.items[0].changed_files).toEqual(['src/file-0.ts']);
    expect(merged?.items[1].error).toBe('Worker 1 failed');
    expect(merged?.hasResults).toBe(true);
  });

  it('reads the exact snapshot shape the Rust scheduler emits', () => {
    // Field-for-field what `snapshot()` in code_mode_swarm.rs serializes:
    // header fields, a full counts table and items with nullable ids and no
    // `task` field (the scheduler keeps the task text in its own store).
    const real = {
      batch_id: 'swarm-8f3a1c0d5e6b7a90',
      key: 'lint-fix',
      project_dir: 'C:/project',
      status: 'running',
      idempotent_replay: false,
      cancelled: false,
      concurrency: 4,
      max_retries: 1,
      created_at_ms: 1_700_000_000_000,
      updated_at_ms: 1_700_000_001_000,
      counts: { total: 3, queued: 1, running: 2, done: 0, failed: 0, cancelled: 0 },
      items: [
        { index: 0, id: '#1', title: '', kind: 'edit', state: 'running', attempts: 1, task_id: 'task-1', dispatch_id: 'dispatch-1', sub_agent_id: 'subagent-1', updated_at_ms: 3 },
        { index: 1, id: '#2', title: 'Audit routes', kind: 'research', state: 'queued', attempts: 0, task_id: null, dispatch_id: null, sub_agent_id: null, updated_at_ms: 3 },
        { index: 2, id: '#3', title: '', kind: 'edit', state: 'running', attempts: 0, task_id: null, dispatch_id: null, sub_agent_id: null, updated_at_ms: 3 },
      ],
    };
    const [snapshot] = parseSwarmBatchOutput(JSON.stringify(real));
    expect(snapshot.batchId).toBe('swarm-8f3a1c0d5e6b7a90');
    expect(snapshot.key).toBe('lint-fix');
    expect(snapshot.status).toBe('running');
    expect(snapshot.concurrency).toBe(4);
    expect(snapshot.counts).toEqual(real.counts);
    expect(snapshot.hasResults).toBe(false);

    const workers = swarmSnapshotToWorkers(snapshot);
    expect(workers).toHaveLength(3);
    expect(workers[0].goal).toBe('#1');
    expect(workers[1].goal).toBe('Audit routes');
    expect(workers[0].taskId).toBe('task-1');
    expect(workers[1].taskId).toBeUndefined();
    expect(workers[0].statusHint).toBe('running');
    expect(workers[1].statusHint).toBe('queued');

    const results = {
      ...real,
      status: 'completed',
      items: real.items.map((item) => ({
        ...item,
        summary: item.state === 'queued' ? null : 'Worker finished',
        error: null,
        changed_files: [],
      })),
    };
    const [parsedResults] = parseSwarmBatchOutput(JSON.stringify(results));
    expect(parsedResults.hasResults).toBe(true);
    expect(swarmSnapshotToWorkers(parsedResults)[0].summary).toBe('Worker finished');
    expect(swarmSnapshotToWorkers(parsedResults)[1].summary).toBeUndefined();
  });

  it('recovers counts from a snapshot the Code Mode call table truncated', () => {
    const states = [...Array(4).fill('running'), ...Array(36).fill('queued')];
    const full = JSON.stringify(statusSnapshot('trunc', states));
    const cut = full.slice(0, full.indexOf('"items"') + 30);
    const output = ['Code Mode calls (1)', '- [1] swarm_batch ok (9 ms)', `  ${cut}`].join('\n');
    expect(() => JSON.parse(cut)).toThrow(); // really truncated

    const expansion = expandDelegationTools([{ id: 'cm', name: 'code_mode', status: 'ok', output }]);
    expect(expansion.entries).toHaveLength(0);
    expect(expansion.batchCounts).toEqual(countsOf(states));
    expect(expansion.batch?.key).toBe('trunc');
    expect(expansion.batch?.status).toBe('running');
  });
});

describe('swarm threshold and counts', () => {
  it('uses the explicit Swarm label only above 20 workers', () => {
    expect(SWARM_WORKER_THRESHOLD).toBe(20);
    const twenty = summarizeDelegation(Array.from({ length: 20 }, () => 'done' as const));
    expect(twenty.total).toBe(20);
    expect(twenty.isSwarm).toBe(false);
    expect(twenty.meta).toBe('done');

    const twentyOne = summarizeDelegation(Array.from({ length: 21 }, () => 'done' as const));
    expect(twentyOne.total).toBe(21);
    expect(twentyOne.isSwarm).toBe(true);
  });

  it('keeps accurate counts for a 100-worker batch', () => {
    const states = [
      ...Array.from({ length: 5 }, () => 'queued'),
      ...Array.from({ length: 10 }, () => 'running'),
      ...Array.from({ length: 60 }, () => 'done'),
      ...Array.from({ length: 20 }, () => 'failed'),
      ...Array.from({ length: 5 }, () => 'cancelled'),
    ];
    const snapshot = parseSwarmBatchOutput(JSON.stringify(resultsSnapshot('hundred', states)))[0];
    const workers = swarmSnapshotToWorkers(snapshot, 'swarm_batch');
    expect(workers).toHaveLength(100);
    const summary = summarizeDelegation(
      workers.map((worker) => (worker.statusHint as 'queued' | 'running' | 'done' | 'failed' | 'cancelled')),
    );
    expect(summary.total).toBe(100);
    expect(summary.isSwarm).toBe(true);
    expect(summary.running).toBe(10);
    expect(summary.queued).toBe(5);
    expect(summary.done).toBe(60);
    expect(summary.failed).toBe(20);
    expect(summary.cancelled).toBe(5);
    expect(summary.meta).toBe('10 running · 5 queued · 60 done · 20 failed · 5 cancelled');

    const aggregate = summarizeSwarmCounts(countsOf(states));
    expect(aggregate).toEqual(summary);
  });
});

describe('expandDelegationTools', () => {
  it('expands consecutive swarm_batch submit/status/results calls into one merged batch', () => {
    const tools = [
      { id: 'c1', name: 'swarm_batch', status: 'ok', input: { op: 'submit', key: 'k' }, output: JSON.stringify(statusSnapshot('k', ['running', 'running', 'queued'])) },
      { id: 'c2', name: 'swarm_batch', status: 'ok', input: { op: 'status', key: 'k' }, output: JSON.stringify(statusSnapshot('k', ['done', 'running', 'queued'])) },
      { id: 'c3', name: 'swarm_batch', status: 'ok', input: { op: 'results', key: 'k' }, output: JSON.stringify(resultsSnapshot('k', ['done', 'failed', 'done'])) },
    ];
    const expansion = expandDelegationTools(tools);
    expect(expansion.batch?.key).toBe('k');
    expect(expansion.batchCounts).toBeUndefined();
    expect(expansion.entries).toHaveLength(3);
    expect(expansion.entries.map((entry) => entry.worker.statusHint)).toEqual(['done', 'failed', 'done']);
    expect(expansion.entries[0].worker.summary).toBe('Finished 0');
    expect(expansion.entries[1].worker.error).toBe('Worker 1 failed');
    expect(expansion.entries[0].worker.attempts).toBe(1);
    expect(expansion.entries[0].worker.batchKey).toBe('k');
    expect(expansion.entries[0].worker.itemId).toBe('item-0');
  });

  it('expands a code_mode output carrying printed batch JSON', () => {
    const output = [
      JSON.stringify(statusSnapshot('cm', ['running', 'queued'])),
      'Code Mode calls (2)',
      '- [1] swarm_batch ok (10 ms)',
      JSON.stringify(resultsSnapshot('cm', ['done', 'failed'])),
    ].join('\n');
    const tool = { id: 'cm', name: 'code_mode', status: 'ok', input: { code: 'await haru.swarm(...)' }, output };
    expect(isDelegationSourceTool(tool)).toBe(true);
    const expansion = expandDelegationTools([tool]);
    expect(expansion.entries).toHaveLength(2);
    expect(expansion.entries.map((entry) => entry.worker.statusHint)).toEqual(['done', 'failed']);
    expect(expansion.entries[0].worker.toolName).toBe('code_mode');
    expect(expansion.batch?.key).toBe('cm');
  });

  it('surfaces counts-only code_mode output as an aggregate without fabricating rows', () => {
    const output = [
      JSON.stringify({
        status: 'running',
        counts: { total: 25, queued: 21, running: 4, done: 0, failed: 0, cancelled: 0 },
      }),
      'Code Mode calls (2)',
      '- [1] swarm_batch ok (12 ms)',
      '- [2] swarm_batch ok (7 ms)',
    ].join('\n');
    const tool = { id: 'cm', name: 'code_mode', status: 'ok', input: { code: '...' }, output };
    const expansion = expandDelegationTools([tool]);
    expect(expansion.entries).toHaveLength(0);
    expect(expansion.batchCounts).toEqual({ total: 25, queued: 21, running: 4, done: 0, failed: 0, cancelled: 0 });
    expect(expansion.batch?.key).toBeUndefined();
    expect(expansion.batch?.status).toBe('running');
  });

  it('leaves a code_mode script without a batch snapshot as a normal tool line', () => {
    const tool = { id: 'cm', name: 'code_mode', status: 'ok', input: { code: '1+1' }, output: '2\nCode Mode calls (0)' };
    expect(isDelegationSourceTool(tool)).toBe(false);
    expect(expandDelegationTools([tool]).entries).toEqual([]);
  });
});


