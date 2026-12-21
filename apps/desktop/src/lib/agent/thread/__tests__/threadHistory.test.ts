import { describe, expect, it } from 'vitest';
import type { HarnessTaskSection } from '../../../api/harness';
import { buildThreadHistory, THREAD_HISTORY_LIMIT } from '../threadHistory';

function section(
  id: string,
  status: string,
  messages: { seq: number; role: 'user' | 'assistant' | 'system'; content: string; ts: number }[],
  taskSeq = 1,
): HarnessTaskSection {
  return {
    task_seq: taskSeq,
    session_id: id,
    dir: '/repo',
    goal: messages[0]?.content ?? '',
    status,
    started_at_ms: 1,
    ended_at_ms: 2,
    turns_used: 1,
    files_changed: [],
    messages,
  };
}

describe('buildThreadHistory', () => {
  it('keeps complete sections and drops interrupted or unanswered runs', () => {
    expect(
      buildThreadHistory({
        sections: [
          section('s1', 'completed', [
            { seq: 0, role: 'user', content: 'Find the bug', ts: 1 },
            { seq: 1, role: 'assistant', content: '', ts: 2 },
            { seq: 2, role: 'assistant', content: 'Fixed it.', ts: 3 },
          ]),
          section('s2', 'aborted', [
            { seq: 0, role: 'user', content: 'Old aborted prompt', ts: 4 },
          ]),
          section('s3', 'failed', [
            { seq: 0, role: 'user', content: 'Failed task', ts: 5 },
            { seq: 1, role: 'assistant', content: 'partial', ts: 6 },
          ]),
          section('s4', 'completed', [
            { seq: 0, role: 'user', content: 'Trailing unanswered', ts: 7 },
          ]),
        ],
      }),
    ).toEqual([
      { role: 'user', content: 'Find the bug' },
      { role: 'assistant', content: 'Fixed it.' },
    ]);
  });

  it('preserves the whole completed turn, not only its final reply', () => {
    expect(
      buildThreadHistory({
        sections: [
          section('s1', 'completed', [
            { seq: 0, role: 'user', content: 'Read a.ts', ts: 1 },
            { seq: 1, role: 'assistant', content: 'a.ts exports foo', ts: 2 },
            { seq: 2, role: 'user', content: 'Now rename it', ts: 3 },
            { seq: 3, role: 'assistant', content: 'Renamed.', ts: 4 },
            // A trailing tool-only assistant row has no reply text; it must not
            // pull the history past the turn's final answer.
            { seq: 4, role: 'assistant', content: '', ts: 5 },
          ]),
        ],
      }),
    ).toEqual([
      { role: 'user', content: 'Read a.ts' },
      { role: 'assistant', content: 'a.ts exports foo' },
      { role: 'user', content: 'Now rename it' },
      { role: 'assistant', content: 'Renamed.' },
    ]);
  });

  it('trims a flat transcript at its last assistant reply', () => {
    expect(
      buildThreadHistory({
        messages: [
          { role: 'user', content: 'Turn 1' },
          { role: 'assistant', content: 'Done 1' },
          { role: 'user', content: 'Interrupted Turn 2' },
        ],
      }),
    ).toEqual([
      { role: 'user', content: 'Turn 1' },
      { role: 'assistant', content: 'Done 1' },
    ]);
  });

  it('caps from the end without splitting the retained turns', () => {
    const messages = Array.from({ length: THREAD_HISTORY_LIMIT + 10 }, (_, index) => ({
      role: index % 2 === 0 ? 'user' : 'assistant',
      content: `m${index}`,
    }));
    const history = buildThreadHistory({ messages });
    expect(history).toHaveLength(THREAD_HISTORY_LIMIT);
    expect(history[history.length - 1].content).toBe(`m${THREAD_HISTORY_LIMIT + 9}`);
  });

  it('returns nothing when there is no assistant reply to anchor a turn', () => {
    expect(buildThreadHistory({ messages: [{ role: 'user', content: 'only me' }] })).toEqual([]);
    expect(buildThreadHistory({})).toEqual([]);
  });
});
