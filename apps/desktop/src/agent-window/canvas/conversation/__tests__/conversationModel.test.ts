import { describe, expect, it } from 'vitest';
import type { HarnessTaskSection } from '../../../../lib/api/harness';
import type { ThreadMarker } from '../../../../lib/api/markers';
import { summarizeActivity } from '../../../conversations/activityGrouping';
import {
  absoluteIn,
  asArray,
  asRecord,
  asText,
  blockActivitySignal,
  buildMinimapMessages,
  buildTimeline,
  flattenSections,
  foldTimelineBlocks,
  isAnswerBlock,
  isRecentTurn,
  isUserBlock,
  isWorkOnlyMessage,
  mergeThreadMessages,
  messageAnswerText,
  messageTools,
  readEvents,
  readReasoning,
  readTools,
  readUsage,
  sameAttachments,
  sameEvents,
  sameFiles,
  sameSources,
  sameTools,
  summarizeActivityBlocks,
  visibleAnswerText,
  type ThreadMessage,
  type TimelineBlock,
} from '../conversationModel';

function message(over: Partial<ThreadMessage> = {}): ThreadMessage {
  return { key: 's1:1', role: 'assistant', content: '', ts: 1_000, ...over };
}

function section(over: Partial<HarnessTaskSection> = {}): HarnessTaskSection {
  return {
    task_seq: 1,
    session_id: 's1',
    thread_id: 't1',
    goal: 'Fix the parser',
    status: 'completed',
    started_at_ms: 1_000,
    ended_at_ms: 2_000,
    turns_used: 3,
    files_changed: [],
    messages: [],
    ...over,
  };
}

describe('conversationModel: untrusted JSON readers', () => {
  it('treats wrong-shaped values as empty instead of throwing', () => {
    expect(asArray(null)).toEqual([]);
    expect(asArray(undefined)).toEqual([]);
    expect(asArray([1, null, 2, undefined])).toEqual([1, 2]);
    expect(asRecord([])).toBeUndefined();
    expect(asRecord(null)).toBeUndefined();
    expect(asRecord({ a: 1 })).toEqual({ a: 1 });
    expect(asText('x')).toBe('x');
    expect(asText(12)).toBe('12');
    expect(asText(null)).toBe('');
  });

  it('reads tools from parts, skipping the stage pseudo-tool', () => {
    const tools = readTools({
      tools: [
        { call_id: 'c1', name: 'read_file', status: 'ok', arguments: { path: 'a.ts' }, output: 'text' },
        { name: 'stage' },
        { name: '' },
        { name: 'grep' },
        'nope',
      ],
    }, 's1');
    expect(tools).toHaveLength(2);
    expect(tools[0]).toMatchObject({ id: 'c1', name: 'read_file', status: 'ok', input: { path: 'a.ts' }, output: 'text' });
    expect(tools[0].sessionId).toBe('s1');
    expect(tools[1]).toMatchObject({ name: 'grep', status: 'ok' });
  });

  it('reads events and reasoning, dropping empty text', () => {
    const events = readEvents({
      events: [
        { kind: 'reasoning', text: 'thinking', duration_ms: 20 },
        { kind: 'message', text: 'answer' },
        { kind: 'commentary', text: '   ' },
        { kind: 'tool', name: 'read_file', status: 'error', arguments: { path: 'a.ts' } },
        { kind: 'tool', name: 'stage' },
        { kind: 'unknown' },
      ],
    });
    expect(events.map((event) => event.kind)).toEqual(['reasoning', 'message', 'tool']);
    expect(events[2]).toMatchObject({ kind: 'tool', tool: { name: 'read_file', status: 'error' } });
    expect(readReasoning({ reasoning: '  ' })).toBeUndefined();
    expect(readReasoning({ reasoning: 'plan' })).toBe('plan');
  });

  it('reads usage only when it carries a token count', () => {
    expect(readUsage(undefined, undefined)).toBeUndefined();
    expect(readUsage({ usage: { duration_ms: 10 } }, undefined)).toBeUndefined();
    expect(readUsage({ usage: { total_tokens: 5, prompt_tokens: 3 } }, undefined)).toMatchObject({
      total_tokens: 5,
      prompt_tokens: 3,
    });
    expect(readUsage(undefined, { completion_tokens: 2, task_ms: 100 })).toMatchObject({
      completion_tokens: 2,
      task_ms: 100,
    });
  });
});

describe('conversationModel: flattenSections', () => {
  it('keeps an interrupted draft visible without treating it as an accepted reply', () => {
    const [draft] = flattenSections([section({ messages: [
      { seq: 1, role: 'assistant', content: 'Partial output', ts: 1000, parts: { draft: true } },
    ] })]);
    expect(draft).toMatchObject({ content: 'Partial output', draft: true, showActions: false });
    expect(isWorkOnlyMessage(draft)).toBe(false);
  });

  it('orders by task and seq and marks the final assistant answer', () => {
    const sections = [
      section({
        task_seq: 2,
        session_id: 's2',
        messages: [
          { seq: 2, role: 'assistant', content: 'second answer', ts: 3_100 },
          { seq: 1, role: 'user', content: 'follow-up', ts: 3_000 },
        ],
      }),
      section({
        messages: [
          { seq: 1, role: 'user', content: 'first prompt', ts: 1_000 },
          { seq: 2, role: 'assistant', content: 'first answer', ts: 1_100 },
        ],
      }),
    ];
    const flat = flattenSections(sections);
    expect(flat.map((m) => m.content)).toEqual(['first prompt', 'first answer', 'follow-up', 'second answer']);
    expect(flat.filter((m) => m.showActions).map((m) => m.content)).toEqual(['second answer']);
  });

  it('attaches changed files only to the assistant turn that closed the section', () => {
    const flat = flattenSections([
      section({
        files_changed: [{ path: 'a.ts', action: 'write' }],
        messages: [
          { seq: 1, role: 'user', content: 'go', ts: 1_000 },
          { seq: 2, role: 'assistant', content: '', ts: 1_100 },
          { seq: 3, role: 'assistant', content: 'done', ts: 1_200 },
        ],
      }),
    ]);
    expect(flat[1].files).toBeUndefined();
    expect(flat[2].files).toEqual([{ path: 'a.ts', action: 'write' }]);
  });

  it('keeps a system notice with title and detail', () => {
    const [notice] = flattenSections([
      section({ messages: [{ seq: 1, role: 'system', content: 'raw', ts: 1_000, parts: { notice_title: 'Indexing', notice_detail: '12 files' } }] }),
    ]);
    expect(notice.notice).toEqual({ title: 'Indexing', detail: '12 files' });
  });
});

describe('conversationModel: answer visibility', () => {
  it('strips a question fence from visible answer text', () => {
    expect(visibleAnswerText('before\n```question\n{"q":1}\n```\nafter')).toBe('before\n\nafter');
    expect(visibleAnswerText('   ')).toBe('');
  });

  it('falls back to message/commentary events when content is empty', () => {
    expect(messageAnswerText(message({
      content: '',
      events: [
        { kind: 'reasoning', text: 'thinking' },
        { kind: 'message', text: 'The answer.' },
      ],
    }))).toBe('The answer.');
    expect(messageAnswerText(message({ content: 'From content' }))).toBe('From content');
  });

  it('folds trace-only turns (including delegations) but never an answer', () => {
    expect(isWorkOnlyMessage(message({
      tools: [{ name: 'read_file', status: 'ok' }],
    }))).toBe(true);
    expect(isWorkOnlyMessage(message({ reasoning: 'thinking' }))).toBe(true);
    expect(isWorkOnlyMessage(message({ content: 'A real answer', tools: [{ name: 'read_file', status: 'ok' }] }))).toBe(false);
    // Delegations fold into the grouped disclosure; a partial answer keeps the
    // turn out of the work fold so history is never hidden.
    expect(isWorkOnlyMessage(message({ tools: [{ name: 'delegate_task', status: 'ok' }] }))).toBe(true);
    expect(isWorkOnlyMessage(message({
      content: 'Partial answer',
      tools: [{ name: 'delegate_task', status: 'ok' }],
    }))).toBe(false);
    expect(isWorkOnlyMessage(message({ showActions: true, tools: [{ name: 'read_file', status: 'ok' }] }))).toBe(false);
    expect(isWorkOnlyMessage(message({ role: 'user', content: 'hi' }))).toBe(false);
  });

  it('prefers events for tool calls when a turn has them', () => {
    const tools = messageTools(message({
      tools: [{ name: 'legacy', status: 'ok' }],
      events: [{ kind: 'tool', tool: { name: 'from-event', status: 'ok' } }],
    }));
    expect(tools.map((tool) => tool.name)).toEqual(['from-event']);
    expect(messageTools(message({ tools: [{ name: 'legacy', status: 'ok' }] })).map((t) => t.name)).toEqual(['legacy']);
  });
});

describe('conversationModel: block signals and grouping predicates', () => {
  const marker = (over: Partial<ThreadMarker> = {}): ThreadMarker => ({
    id: 'm1',
    thread_id: 't1',
    session_id: 's1',
    kind: 'model',
    payload: {},
    created_at_ms: 1_000,
    ...over,
  });

  it('classifies work, run, system and marker blocks; prose has no signal', () => {
    const workBlock: TimelineBlock = {
      kind: 'work',
      key: 'work:1',
      messages: [message({ tools: [{ name: 'read_file', status: 'ok' }] })],
    };
    expect(blockActivitySignal(workBlock)).toMatchObject({ kind: 'work', reasoning: false });

    const runBlock: TimelineBlock = {
      kind: 'item',
      key: 'run:1',
      item: {
        kind: 'run',
        key: 'run:1',
        ts: 1,
        run: { sessionId: 's1', ts: 1, outcome: 'completed', label: 'Run completed' },
      },
    };
    expect(blockActivitySignal(runBlock)).toMatchObject({ kind: 'run', outcome: 'completed' });

    const systemBlock: TimelineBlock = {
      kind: 'item',
      key: 'msg:sys',
      item: {
        kind: 'message',
        key: 'msg:sys',
        ts: 1,
        message: message({ key: 'sys', role: 'system', content: 'notice', notice: { title: 'T', detail: 'D' } }),
      },
    };
    expect(blockActivitySignal(systemBlock)).toMatchObject({ kind: 'system', title: 'T', detail: 'D' });

    const markerBlock: TimelineBlock = {
      kind: 'item',
      key: 'mark:m1',
      item: { kind: 'marker', key: 'mark:m1', ts: 1, marker: marker({ kind: 'profile' }) },
    };
    expect(blockActivitySignal(markerBlock)).toMatchObject({ kind: 'marker', markerKind: 'profile' });

    const proseBlock: TimelineBlock = {
      kind: 'item',
      key: 'msg:prose',
      item: { kind: 'message', key: 'msg:prose', ts: 1, message: message({ content: 'An answer.' }) },
    };
    expect(blockActivitySignal(proseBlock)).toBeNull();
    expect(summarizeActivityBlocks([workBlock, runBlock])).toEqual(
      summarizeActivity([
        { kind: 'work', tools: [{ name: 'read_file', status: 'ok' }], reasoning: false },
        { kind: 'run', outcome: 'completed', title: 'Run completed', detail: undefined },
      ]),
    );
  });

  it('splits a timeline into run segments at user and answer blocks', () => {
    const userBlock: TimelineBlock = {
      kind: 'item',
      key: 'msg:u',
      item: { kind: 'message', key: 'msg:u', ts: 1, message: message({ key: 'u', role: 'user', content: 'go' }) },
    };
    const answerBlock: TimelineBlock = {
      kind: 'item',
      key: 'msg:a',
      item: { kind: 'message', key: 'msg:a', ts: 2, message: message({ key: 'a', content: 'done' }) },
    };
    expect(isUserBlock(userBlock)).toBe(true);
    expect(isUserBlock(answerBlock)).toBe(false);
    expect(isAnswerBlock(answerBlock)).toBe(true);
    expect(isAnswerBlock(userBlock)).toBe(false);
  });
});

describe('conversationModel: small pure helpers', () => {
  it('joins absolute and relative paths', () => {
    expect(absoluteIn('C:/project', 'src/a.ts')).toBe('C:/project/src/a.ts');
    expect(absoluteIn('C:/project/', 'src/a.ts')).toBe('C:/project/src/a.ts');
    // A leading slash is already absolute (POSIX-style path) and is kept.
    expect(absoluteIn('C:/project', '/src/a.ts')).toBe('/src/a.ts');
    expect(absoluteIn('C:/project', 'C:/elsewhere/a.ts')).toBe('C:/elsewhere/a.ts');
    expect(absoluteIn(null, 'src/a.ts')).toBe('src/a.ts');
  });

  it('treats only recent turns as feedback candidates', () => {
    expect(isRecentTurn(undefined)).toBe(false);
    expect(isRecentTurn(Date.now())).toBe(true);
    expect(isRecentTurn(Math.floor(Date.now() / 1000))).toBe(true);
    expect(isRecentTurn(Date.now() - 31 * 60 * 1000)).toBe(false);
  });

  it('compares row collections by value', () => {
    const toolA = [{ name: 'read_file', status: 'ok' }];
    const toolB = [{ name: 'read_file', status: 'ok' }];
    expect(sameTools(toolA, toolB)).toBe(true);
    expect(sameTools(toolA, [{ name: 'read_file', status: 'error' }])).toBe(false);
    expect(sameEvents([{ kind: 'message', text: 'a' }], [{ kind: 'message', text: 'a' }])).toBe(true);
    expect(sameEvents([{ kind: 'message', text: 'a' }], [{ kind: 'message', text: 'b' }])).toBe(false);
    expect(sameFiles([{ path: 'a', action: 'write' }], [{ path: 'a', action: 'write' }])).toBe(true);
    expect(sameFiles([{ path: 'a', action: 'write' }], [{ path: 'b', action: 'write' }])).toBe(false);
    expect(sameSources([{ url: 'u', title: 't' }], [{ url: 'u', title: 't' }])).toBe(true);
    expect(sameSources([{ url: 'u', title: 't' }], [{ url: 'v', title: 't' }])).toBe(false);
    expect(sameAttachments([{ path: 'p', mediaType: 'image/png' } as never], [{ path: 'p', mediaType: 'image/png' } as never])).toBe(true);
    expect(sameAttachments([{ path: 'p', mediaType: 'image/png' } as never], [{ path: 'p', mediaType: 'image/jpeg' } as never])).toBe(false);
  });
});

describe('conversationModel: row building', () => {
  it('merges durable rows with the fallback and overlays live tools', () => {
    const durable = [
      message({
        key: 's1:1',
        role: 'user',
        content: 'hi',
        ts: 10,
        tools: [{ id: 'c1', name: 'read_file', status: 'running' }],
      }),
    ];
    // The fallback repeats the durable row by content and adds a new one.
    const fallback = [
      message({ key: 'old:1', role: 'user', content: 'hi', ts: 10 }),
      message({ key: 'old:2', content: 'fallback answer', ts: 20 }),
    ];
    const merged = mergeThreadMessages(
      durable,
      fallback,
      [{ id: 'c1', name: 'read_file', status: 'ok', output: 'done' }],
      new Set(['s1']),
    );
    expect(merged.map((row) => row.content)).toEqual(['hi', 'fallback answer']);
    expect(merged[0].tools?.[0]).toMatchObject({ status: 'ok', output: 'done' });

    // A persisted output is never overwritten by a live row.
    const persisted = [
      message({ key: 's1:1', tools: [{ id: 'c1', name: 'read_file', status: 'ok', output: 'saved' }] }),
    ];
    const kept = mergeThreadMessages(
      persisted,
      [],
      [{ id: 'c1', name: 'read_file', status: 'running', output: 'live' }],
      new Set(['s1']),
    );
    expect(kept[0].tools?.[0].output).toBe('saved');

    // No durable rows at all: the fallback is the transcript.
    expect(mergeThreadMessages([], fallback, [], new Set())).toBe(fallback);
  });

  it('builds minimap bars pairing each prompt with the reply that followed it', () => {
    const long = 'x'.repeat(400);
    const bars = buildMinimapMessages([
      message({ key: 'a', role: 'user', content: '  first   prompt ', ts: 1 }),
      message({ key: 'b', content: 'first answer', ts: 2 }),
      message({ key: 'c', role: 'user', content: 'second', ts: 3 }),
      message({ key: 'd', content: long, ts: 4 }),
      message({ key: 'e', role: 'user', content: '   ', ts: 5 }),
    ]);
    expect(bars.map((bar) => bar.key)).toEqual(['a', 'c']);
    expect(bars[0]).toMatchObject({ text: 'first prompt', reply: 'first answer', timestamp: 1 });
    expect(bars[1].reply).toHaveLength(320);
  });

  it('lays messages, markers, checkpoints and run rows on one sorted timeline', () => {
    const timeline = buildTimeline(
      [message({ key: 'm1', ts: 30 })],
      [{ id: 'mk1', thread_id: 't1', session_id: 's1', kind: 'profile', payload: {}, created_at_ms: 10 }],
      [
        { id: 'ck1', changed_files: 2, created_at_ms: 20 } as never,
        { id: 'ck-empty', changed_files: 0, created_at_ms: 40 } as never,
      ],
      [{ sessionId: 's1', ts: 25, outcome: 'completed', label: 'Run completed' }],
    );
    expect(timeline.map((item) => item.key)).toEqual(['mark:mk1', 'ckpt:ck1', 'run:s1', 'msg:m1']);
  });

  it('folds consecutive trace-only turns into one work block', () => {
    const trace = (key: string, tool: string) =>
      message({ key, tools: [{ name: tool, status: 'ok' }] });
    const blocks = foldTimelineBlocks([
      { kind: 'message', key: 'msg:u', ts: 1, message: message({ key: 'u', role: 'user', content: 'go' }) },
      { kind: 'message', key: 'msg:w1', ts: 2, message: trace('w1', 'read_file') },
      { kind: 'message', key: 'msg:w2', ts: 3, message: trace('w2', 'grep') },
      { kind: 'message', key: 'msg:a', ts: 4, message: message({ key: 'a', content: 'answer' }) },
    ]);
    expect(blocks.map((block) => block.kind)).toEqual(['item', 'work', 'item']);
    if (blocks[1].kind === 'work') expect(blocks[1].messages).toHaveLength(2);

    // One trace-only turn with a single call stays an ordinary row.
    const single = foldTimelineBlocks([
      { kind: 'message', key: 'msg:w', ts: 1, message: trace('w', 'read_file') },
    ]);
    expect(single[0].kind).toBe('item');
  });
});
