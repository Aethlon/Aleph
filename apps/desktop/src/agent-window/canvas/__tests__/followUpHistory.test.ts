import { describe, expect, it } from 'vitest';
import { buildFollowUpHistory } from '../followUpHistory';
import type { HarnessTaskSection } from '../../../lib/api/harness';

function section(
  id: string,
  status: string,
  messages: { seq: number; role: 'user' | 'assistant'; content: string; ts: number }[],
): HarnessTaskSection {
  return {
    task_seq: 1,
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

describe('buildFollowUpHistory', () => {
  it('excludes aborted, failed, and incomplete sections without assistant replies', () => {
    const sections: HarnessTaskSection[] = [
      section('s1', 'completed', [
        { seq: 0, role: 'user', content: 'Find select bug', ts: 1 },
        { seq: 1, role: 'assistant', content: 'Fixed Select.tsx listener.', ts: 2 },
      ]),
      section('s2', 'aborted', [
        { seq: 0, role: 'user', content: 'Old aborted prompt', ts: 3 },
      ]),
      section('s3', 'failed', [
        { seq: 0, role: 'user', content: 'Failed task', ts: 4 },
        { seq: 1, role: 'assistant', content: '', ts: 5 },
      ]),
      section('s4', 'completed', [
        { seq: 0, role: 'user', content: 'Trailing unanswered prompt', ts: 6 },
      ]),
    ];

    expect(buildFollowUpHistory(sections, [])).toEqual([
      { role: 'user', content: 'Find select bug' },
      { role: 'assistant', content: 'Fixed Select.tsx listener.' },
    ]);
  });

  it('trims trailing unanswered fallback user messages when sections are absent', () => {
    expect(
      buildFollowUpHistory([], [
        { role: 'user', content: 'Turn 1' },
        { role: 'assistant', content: 'Done 1' },
        { role: 'user', content: 'Interrupted Turn 2' },
      ]),
    ).toEqual([
      { role: 'user', content: 'Turn 1' },
      { role: 'assistant', content: 'Done 1' },
    ]);
  });
});
