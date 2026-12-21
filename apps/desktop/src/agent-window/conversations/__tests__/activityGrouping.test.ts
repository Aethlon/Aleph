import { describe, expect, it } from 'vitest';
import {
  MAX_ACTIVITY_GROUPS,
  activityToolKind,
  buildActivityRuns,
  capActivityRuns,
  orderActivityAfterAnswer,
  summarizeActivity,
  wordLimit,
  type ActivitySignal,
} from '../activityGrouping';

function signal(over: Partial<ActivitySignal> = {}): ActivitySignal {
  return { kind: 'work', ...over };
}

describe('activityGrouping summary', () => {
  it('caps every summary at four words', () => {
    expect(wordLimit('one two three four five')).toBe('one two three four');
    expect(wordLimit('  Thinking   through the request ')).toBe('Thinking through the request');
  });

  it('names read work by file count', () => {
    const summary = summarizeActivity([
      signal({
        tools: [
          { name: 'read_file', status: 'ok' },
          { name: 'view_file_range', status: 'ok' },
          { name: 'batch_read', status: 'ok' },
        ],
      }),
    ]);
    expect(summary.summary).toBe('Reading 3 files');
    expect(summary.hasError).toBe(false);
  });

  it('prefers edits over reads and keeps the count honest', () => {
    const summary = summarizeActivity([
      signal({
        tools: [
          { name: 'read_file', status: 'ok' },
          { name: 'apply_patch', status: 'ok' },
          { name: 'write_to_file', status: 'ok' },
        ],
      }),
    ]);
    expect(summary.summary).toBe('Editing 2 files');
  });

  it('recognises a test command and a plain command', () => {
    expect(
      summarizeActivity([signal({ tools: [{ name: 'run_command', input: { command: 'npm run test' } }] })])
        .summary,
    ).toBe('Running tests');
    expect(
      summarizeActivity([signal({ tools: [{ name: 'run_command', input: { command: 'git status' } }] })])
        .summary,
    ).toBe('Running commands');
  });

  it('does not mistake a word containing "test" for a test command', () => {
    expect(activityToolKind({ name: 'run_command', input: { command: 'cat latest.log' } })).toBe('run');
  });

  it('summarises reasoning alone as Thinking', () => {
    const summary = summarizeActivity([signal({ reasoning: true })]);
    expect(summary.summary).toBe('Thinking');
    expect(summary.running).toBe(false);
  });

  it('marks a running tool as running', () => {
    const summary = summarizeActivity([
      signal({ tools: [{ name: 'read_file', status: 'running' }] }),
    ]);
    expect(summary.summary).toBe('Reading 1 file');
    expect(summary.running).toBe(true);
  });

  it('reads a completed lifecycle row as Done', () => {
    expect(summarizeActivity([signal({ kind: 'run', outcome: 'completed' })]).summary).toBe('Done');
  });

  it('keeps a failed run an error and never calls it Done', () => {
    const summary = summarizeActivity([
      signal({ kind: 'work', tools: [{ name: 'read_file', status: 'ok' }] }),
      signal({ kind: 'run', outcome: 'failed', detail: 'The provider rejected the key.' }),
    ]);
    expect(summary.summary).toBe('Run failed');
    expect(summary.hasError).toBe(true);
  });

  it('flags a failed tool even without a run row', () => {
    const summary = summarizeActivity([
      signal({ tools: [{ name: 'read_file', status: 'failed' }] }),
    ]);
    expect(summary.summary).toBe('Tool failed');
    expect(summary.hasError).toBe(true);
  });

  it('keeps a stopped run distinct from a failure', () => {
    const summary = summarizeActivity([signal({ kind: 'run', outcome: 'stopped' })]);
    expect(summary.summary).toBe('Run stopped');
    expect(summary.hasError).toBe(false);
  });

  it('labels system notices from their own title', () => {
    expect(
      summarizeActivity([
        signal({ kind: 'system', title: 'Background activity' }),
        signal({ kind: 'system', title: 'Background activity' }),
      ]).summary,
    ).toBe('Background activity');
    expect(
      summarizeActivity([
        signal({ kind: 'system', title: 'Background activity' }),
        signal({ kind: 'system', title: 'Instructions updated' }),
      ]).summary,
    ).toBe('System notes');
  });

  it('labels compact markers', () => {
    expect(summarizeActivity([signal({ kind: 'marker', markerKind: 'profile' })]).summary).toBe(
      'Model switched',
    );
    expect(summarizeActivity([signal({ kind: 'marker', markerKind: 'instructions' })]).summary).toBe(
      'Instructions updated',
    );
  });
});

describe('activity grouping runs', () => {
  const isActivity = (value: string) => value.startsWith('a');

  it('folds consecutive activity entries into one run', () => {
    const runs = buildActivityRuns(['a1', 'a2', 'm1', 'a3', 'a4', 'a5'], isActivity, (value) => value);
    expect(runs.map((run) => (run.kind === 'activity' ? run.entries : run.entry))).toEqual([
      ['a1', 'a2'],
      'm1',
      ['a3', 'a4', 'a5'],
    ]);
  });

  it('leaves a lone activity entry plain', () => {
    const runs = buildActivityRuns(['m1', 'a1', 'm2'], isActivity, (value) => value);
    expect(runs).toEqual([
      { kind: 'plain', key: 'm1', entry: 'm1' },
      { kind: 'plain', key: 'a1', entry: 'a1' },
      { kind: 'plain', key: 'm2', entry: 'm2' },
    ]);
  });

  it('can force single entries behind the wrapper', () => {
    const runs = buildActivityRuns(['a1'], isActivity, (value) => value, 1);
    expect(runs[0].kind).toBe('activity');
  });

  it('caps visible groups and coalesces the older ones', () => {
    const items = Array.from({ length: 20 }, (_, index) => `a${index}`);
    const runs = buildActivityRuns(items, isActivity, (value) => value);
    expect(runs).toHaveLength(1); // consecutive: one long run

    // Interleave so every activity run is separate.
    const mixed = items.flatMap((value, index) => [value, `m${index}`]);
    const split = buildActivityRuns(mixed, isActivity, (value) => value, 1);
    const capped = capActivityRuns(split);
    const groups = capped.filter((run) => run.kind === 'activity');
    expect(groups).toHaveLength(MAX_ACTIVITY_GROUPS);
    const earlier = groups[0];
    expect(earlier.kind === 'activity' && earlier.key).toBe('activity:earlier');
    expect(earlier.kind === 'activity' && earlier.coalesced).toBe(20 - (MAX_ACTIVITY_GROUPS - 1));
    // The newest runs survive individually and in order.
    const tail = groups.slice(1).flatMap((run) => (run.kind === 'activity' ? run.entries : []));
    expect(tail).toEqual(['a15', 'a16', 'a17', 'a18', 'a19']);
  });

  it('is a no-op below the cap', () => {
    const runs = buildActivityRuns(['a1', 'a2'], isActivity, (value) => value);
    expect(capActivityRuns(runs)).toEqual(runs);
  });

  it('never coalesces an error group into Earlier activity', () => {
    const items = Array.from({ length: 20 }, (_, index) => `a${index}`);
    const mixed = items.flatMap((value, index) => [value, `m${index}`]);
    const split = buildActivityRuns(mixed, isActivity, (value) => value, 1);
    const isError = (entries: string[]) => entries.includes('a3');
    const capped = capActivityRuns(split, MAX_ACTIVITY_GROUPS, isError);
    const groups = capped.filter(
      (run): run is Extract<typeof run, { kind: 'activity' }> => run.kind === 'activity',
    );
    const earlier = groups[0];
    expect(earlier.key).toBe('activity:earlier');
    expect(earlier.entries).not.toContain('a3');
    // The error run stays its own row, in its original position.
    expect(groups.some((group) => group.key !== 'activity:earlier' && group.entries.includes('a3'))).toBe(true);
  });
});

describe('activity ordering', () => {
  const isActivity = (value: string) => value.startsWith('a');
  const isBoundary = (value: string) => value.startsWith('u');
  const isAnswer = (value: string) => value.startsWith('m');
  const runsOf = (items: string[]) => buildActivityRuns(items, isActivity, (value) => value, 1);
  const shape = (runs: ReturnType<typeof runsOf>) =>
    runs.map((run) => (run.kind === 'activity' ? `activity:${run.entries.join('+')}` : run.entry));

  it('puts the assistant answer before the collapsed activity row', () => {
    expect(shape(orderActivityAfterAnswer(runsOf(['a1', 'a2', 'm1']), isBoundary, isAnswer))).toEqual([
      'm1',
      'activity:a1+a2',
    ]);
  });

  it('orders every segment independently around its own answer', () => {
    const ordered = orderActivityAfterAnswer(
      runsOf(['a1', 'm1', 'u1', 'a2', 'a3', 'm2']),
      isBoundary,
      isAnswer,
    );
    expect(shape(ordered)).toEqual(['m1', 'activity:a1', 'u1', 'm2', 'activity:a2+a3']);
  });

  it('leaves a segment without an answer in its original order', () => {
    const runs = runsOf(['a1', 'a2', 'x1']);
    expect(orderActivityAfterAnswer(runs, isBoundary, isAnswer)).toEqual(runs);
  });
});
