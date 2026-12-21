import type { HarnessTaskSection } from '../../../lib/api/harness';
import type { ThreadCheckpoint } from '../../../lib/api/checkpoints';
import type { ThreadMarker } from '../../../lib/api/markers';
import { attachmentsFromParts, type AttachmentData } from '../../../components/ai-elements/attachments';
import { parseModelSources, type SourceItem } from '../../../components/ai-elements/sources';
import { isCompactMarker } from '../../../packages/agent-ui/transcript/markerFormat';
import type { ActivitySignal } from '../../conversations/activityGrouping';
import { summarizeActivity } from '../../conversations/activityGrouping';
import type { RunStatusRow } from '../runLifecycle';
import { extractAttachmentDisplay } from '../attachmentDisplay';
import { tasksToPlan } from '../../plan/planTasks';
import type { ExecutionPlan } from '../../../lib/agent/plan-store';

export interface ThreadTool {
  id?: string;
  sessionId?: string;
  name: string;
  status: string;
  input?: Record<string, unknown>;
  output?: string;
  startedAt?: number;
  endedAt?: number;
}

export interface ThreadFile {
  path: string;
  action: string;
}

export type ThreadEvent =
  | { kind: 'reasoning'; text: string; duration_ms?: number; ts?: number }
  | { kind: 'commentary'; text: string; ts?: number }
  | { kind: 'tool'; tool: ThreadTool; ts?: number }
  | { kind: 'message'; text: string; ts?: number };

export interface RunSummary {
  durationMs?: number;
  tokPerSec?: number;
  tokens?: number;
}

export interface ThreadMessage {
  draft?: boolean;
  key: string;
  role: 'user' | 'assistant' | 'system';
  notice?: { title: string; detail: string };
  content: string;
  ts: number;
  goal?: string;
  reasoning?: string;
  tools?: ThreadTool[];
  events?: ThreadEvent[];
  files?: ThreadFile[];
  sources?: SourceItem[];
  attachments?: AttachmentData[];
  usage?: { total_tokens?: number; prompt_tokens?: number; completion_tokens?: number; duration_ms?: number; task_ms?: number };
  /** Timing and throughput for the run that ended on this assistant turn. */
  runSummary?: RunSummary;
  /** Only the final assistant turn gets the end-of-thread copy action. */
  showActions?: boolean;
}

/**
 * Time taken and output throughput for one run. Duration prefers the whole
 * task time, then the section wall time, then the provider call; tok/s uses
 * completion tokens over the provider call time when both exist.
 */
export function summarizeRun(
  section: Pick<HarnessTaskSection, 'started_at_ms' | 'ended_at_ms'>,
  usage?: ThreadMessage['usage'],
): RunSummary | undefined {
  const wall =
    typeof section.ended_at_ms === 'number' && section.ended_at_ms > section.started_at_ms
      ? section.ended_at_ms - section.started_at_ms
      : undefined;
  const durationMs = usage?.task_ms ?? wall ?? usage?.duration_ms;
  const tokens =
    usage?.total_tokens ??
    (usage ? (usage.prompt_tokens ?? 0) + (usage.completion_tokens ?? 0) : undefined);
  const completion = usage?.completion_tokens;
  const callMs = usage?.duration_ms && usage.duration_ms > 0 ? usage.duration_ms : undefined;
  let tokPerSec: number | undefined;
  if (callMs && completion && completion > 0) {
    tokPerSec = completion / (callMs / 1000);
  } else if (durationMs && durationMs > 0 && tokens && tokens > 0) {
    tokPerSec = tokens / (durationMs / 1000);
  }
  if (!durationMs && !tokPerSec) return undefined;
  return { durationMs, tokPerSec, tokens: tokens && tokens > 0 ? tokens : undefined };
}

export type TimelineItem =
  | { kind: 'message'; key: string; ts: number; message: ThreadMessage }
  | { kind: 'marker'; key: string; ts: number; marker: ThreadMarker }
  | { kind: 'workspace'; key: string; ts: number; checkpoint: ThreadCheckpoint }
  | { kind: 'run'; key: string; ts: number; run: RunStatusRow };

export type TimelineBlock =
  | { kind: 'item'; key: string; item: TimelineItem }
  | { kind: 'work'; key: string; messages: ThreadMessage[] };

export function asRecord(value: unknown): Record<string, unknown> | undefined {
  return value && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined;
}

/** Persisted JSON is untrusted: a malformed field must read as empty, never
 *  become the `undefined.map` that blanks a thread. */
export function asArray<T>(value: T[] | null | undefined): T[] {
  return Array.isArray(value) ? value.filter(Boolean) : [];
}

export function asText(value: unknown): string {
  return typeof value === 'string' ? value : value == null ? '' : String(value);
}

export function readTools(parts: unknown, sessionId?: string): ThreadTool[] {
  if (!parts || typeof parts !== 'object') return [];
  const raw = (parts as Record<string, unknown>).tools;
  if (!Array.isArray(raw)) return [];
  return raw
    .map((t): ThreadTool | null => {
      if (!t || typeof t !== 'object') return null;
      const row = t as Record<string, unknown>;
      const name = typeof row.name === 'string' ? row.name : '';
      if (!name || name === 'stage') return null;
      return {
        sessionId,
        id: typeof row.call_id === 'string' ? row.call_id : undefined,
        name,
        status: typeof row.status === 'string' ? row.status : 'ok',
        input: asRecord(row.arguments) ?? asRecord(row.input),
        output: typeof row.output === 'string' ? row.output : undefined,
      };
    })
    .filter((t): t is ThreadTool => t !== null);
}

export function readEvents(parts: unknown, sessionId?: string): ThreadEvent[] {
  if (!parts || typeof parts !== 'object') return [];
  const raw = (parts as Record<string, unknown>).events;
  if (!Array.isArray(raw)) return [];
  const out: ThreadEvent[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const row = item as Record<string, unknown>;
    const kind = row.kind;
    const ts = typeof row.ts === 'number' ? row.ts : undefined;
    if (kind === 'reasoning' && typeof row.text === 'string' && row.text.trim()) {
      out.push({
        kind: 'reasoning',
        text: row.text,
        duration_ms: typeof row.duration_ms === 'number' ? row.duration_ms : undefined,
        ts,
      });
    } else if ((kind === 'commentary' || kind === 'message') && typeof row.text === 'string' && row.text.trim()) {
      out.push({ kind, text: row.text, ts });
    } else if (kind === 'tool' && typeof row.name === 'string' && row.name && row.name !== 'stage') {
      out.push({
        kind: 'tool',
        ts,
        tool: {
          sessionId,
          id: typeof row.call_id === 'string' ? row.call_id : undefined,
          name: row.name,
          status: typeof row.status === 'string' ? row.status : 'ok',
          input: asRecord(row.arguments) ?? asRecord(row.input),
          output: typeof row.output === 'string' ? row.output : undefined,
        },
      });
    }
  }
  return out;
}

export function readReasoning(parts: unknown): string | undefined {
  if (!parts || typeof parts !== 'object') return undefined;
  const value = (parts as Record<string, unknown>).reasoning;
  return typeof value === 'string' && value.trim() ? value : undefined;
}

export function readSources(parts: unknown): ThreadMessage['sources'] {
  return parseModelSources(parts);
}

export function readUsage(parts: unknown, raw: unknown): ThreadMessage['usage'] {
  const fromMessage = asRecord(raw);
  const fromParts = parts && typeof parts === 'object' ? asRecord((parts as Record<string, unknown>).usage) : undefined;
  const source = fromMessage ?? fromParts;
  if (!source) return undefined;
  const total = typeof source.total_tokens === 'number' ? source.total_tokens : undefined;
  const duration = typeof source.duration_ms === 'number' ? source.duration_ms : undefined;
  const task = typeof source.task_ms === 'number' ? source.task_ms : undefined;
  const prompt = typeof source.prompt_tokens === 'number' ? source.prompt_tokens : undefined;
  const completion = typeof source.completion_tokens === 'number' ? source.completion_tokens : undefined;
  if (total === undefined && prompt === undefined && completion === undefined) return undefined;
  return { total_tokens: total, prompt_tokens: prompt, completion_tokens: completion, duration_ms: duration, task_ms: task };
}

export function flattenSections(sections: HarnessTaskSection[]): ThreadMessage[] {
  const out: ThreadMessage[] = [];
  const safeSections = asArray(sections);
  for (const s of [...safeSections].sort((a, b) => (a?.task_seq ?? 0) - (b?.task_seq ?? 0))) {
    if (!s || typeof s !== 'object') continue;
    const sectionMessages = asArray(s.messages)
      .filter((m) => m && typeof m === 'object')
      .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0));
    const lastAssistant = [...sectionMessages].reverse().find((m) => m.role === 'assistant');
    for (const m of sectionMessages) {
      const content = asText(m.content);
      const usage = readUsage(m.parts, m.usage);
      const isRunEnd = Boolean(lastAssistant && m.seq === lastAssistant.seq);
      out.push({
        key: `${asText(s.session_id)}:${asText(m.seq)}`,
        role: m.role === 'user' || m.role === 'assistant' || m.role === 'system' ? m.role : 'system',
        content,
        draft: m.role === 'assistant' && asRecord(m.parts)?.draft === true,
        notice: m.role === 'system' ? {
          title: asText(asRecord(m.parts)?.notice_title) || 'System notice',
          detail: asText(asRecord(m.parts)?.notice_detail) || content,
        } : undefined,
        ts: typeof m.ts === 'number' ? m.ts : 0,
        goal: s.goal,
        reasoning: readReasoning(m.parts),
        tools: readTools(m.parts, s.session_id),
        events: readEvents(m.parts, s.session_id),
        sources: readSources(m.parts),
        attachments: attachmentsFromParts(m.parts),
        usage,
        runSummary: isRunEnd ? summarizeRun(s, usage) : undefined,
        // The run's changed files belong to the assistant turn that closed it,
        // not to every message in the section.
        files: isRunEnd ? asArray(s.files_changed) : undefined,
      });
    }
  }
  const sorted = out.sort((a, b) => a.ts - b.ts);
  const finalAssistant = [...sorted].reverse().find((message) => message.role === 'assistant' && !message.draft && messageAnswerText(message));
  for (const message of sorted) {
    message.showActions = message === finalAssistant;
  }
  return sorted;
}

/** A run that just finished; older threads do not nag on open. */
export function isRecentTurn(ts: number | undefined): boolean {
  if (!ts) return false;
  const ms = ts > 1e12 ? ts : ts * 1000;
  return Date.now() - ms < 30 * 60 * 1000;
}

export function sameTools(a?: ThreadTool[], b?: ThreadTool[]): boolean {
  if (a === b) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  return a.every(
    (x, i) => Boolean(x && b[i]) && x.name === b[i].name && x.status === b[i].status && x.output === b[i].output && x.input === b[i].input,
  );
}

export function sameEvents(a?: ThreadEvent[], b?: ThreadEvent[]): boolean {
  if (a === b) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  return a.every((x, i) => {
    const y = b[i];
    if (!x || !y || x.kind !== y.kind) return false;
    if (x.kind === 'tool' && y.kind === 'tool') {
      return Boolean(x.tool && y.tool) && x.tool.name === y.tool.name && x.tool.status === y.tool.status && x.tool.output === y.tool.output;
    }
    if ('text' in x && 'text' in y) return x.text === y.text;
    return false;
  });
}

export function sameFiles(a?: ThreadFile[], b?: ThreadFile[]): boolean {
  if (a === b) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  return a.every((x, i) => Boolean(x && b[i]) && x.path === b[i].path && x.action === b[i].action);
}

export function sameSources(a?: SourceItem[], b?: SourceItem[]): boolean {
  if (a === b) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  return a.every((x, i) => Boolean(x && b[i]) && x.url === b[i].url && x.title === b[i].title);
}

export function sameAttachments(a?: AttachmentData[], b?: AttachmentData[]): boolean {
  if (a === b) return true;
  if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
  return a.every((x, i) => Boolean(x && b[i]) && x.path === b[i].path && x.mediaType === b[i].mediaType);
}

/**
 * The prose a reader can actually see in a reply. A `question` fence renders
 * through the docked card (or nowhere, once the turn has passed), so it is not
 * answer text; every other block - including widget fences - is visible output.
 */
export function visibleAnswerText(content: string): string {
  return content
    .replace(/```question[^\n]*\r?\n[\s\S]*?```/g, '')
    .trim();
}

/**
 * The answer a message carries, wherever the loop stored it. The native loop
 * can persist the final prose in `content` or only as a `message`/`commentary`
 * event in `parts.events`; reading just `content` made the second shape look
 * like an empty work-only turn and folded the answer into the collapsed trace.
 */
export function messageAnswerText(message: ThreadMessage): string {
  const fromContent = visibleAnswerText(asText(message.content));
  if (fromContent) return fromContent;
  const fromEvents = asArray(message.events)
    .flatMap((event) =>
      event && (event.kind === 'message' || event.kind === 'commentary')
        ? [asText(event.text)]
        : [],
    )
    .filter((text) => text.trim())
    .join('\n\n');
  return visibleAnswerText(fromEvents);
}

/**
 * True for an intermediate assistant turn that exists only to carry trace
 * output. The native loop emits one of these per tool call; the timeline folds
 * consecutive ones into a single WorkBurst. Delegations fold too: the burst
 * renders every consecutive delegate call as one grouped disclosure, so the
 * worker confirmation stays visible without repeating a card per message.
 *
 * A message with answer text is never work-only, even after a follow-up makes
 * it stop being the thread's final reply. Folding it into the collapsed
 * "Worked" line hid the previous answer as soon as the next turn landed.
 */
export function isWorkOnlyMessage(message: ThreadMessage): boolean {
  if (message.role !== 'assistant' || message.showActions === true) return false;
  if (messageAnswerText(message).length > 0) return false;
  const tools = messageTools(message);
  return tools.length > 0 ||
    Boolean(asText(message.reasoning).trim()) ||
    Boolean(asArray(message.events).some((event) => event.kind === 'reasoning'));
}

export function messageTools(message: ThreadMessage): ThreadTool[] {
  const events = asArray(message.events);
  if (events.length) {
    return events.flatMap((event) =>
      event?.kind === 'tool' && event.tool ? [event.tool] : [],
    );
  }
  return asArray(message.tools).filter((tool) => Boolean(tool) && typeof tool.name === 'string');
}

/**
 * What a timeline block contributes to the activity wrapper, or null when the
 * block is content the reader should see directly (prose, checkpoints, rich
 * markers). Kept next to `messageTools` so the summary sees exactly the tool
 * calls the transcript renders.
 */
export function blockActivitySignal(block: TimelineBlock): ActivitySignal | null {
  const workSignal = (messages: ThreadMessage[]): ActivitySignal | null => {
    const tools = messages.flatMap(messageTools).map((tool) => ({
      name: tool.name,
      status: tool.status,
      input: tool.input,
      output: tool.output,
    }));
    const reasoning = messages.some(
      (message) =>
        Boolean(asText(message.reasoning).trim()) ||
        asArray(message.events).some((event) => event?.kind === 'reasoning'),
    );
    if (tools.length === 0 && !reasoning) return null;
    return { kind: 'work', tools, reasoning };
  };

  if (block.kind === 'work') return workSignal(block.messages);
  const item = block.item;
  if (item.kind === 'run') {
    return {
      kind: 'run',
      outcome: item.run.outcome,
      title: item.run.label,
      detail: item.run.reason,
    };
  }
  if (item.kind === 'message') {
    if (item.message.role === 'system') {
      return {
        kind: 'system',
        title: item.message.notice?.title ?? 'System notice',
        detail: asText(item.message.notice?.detail ?? item.message.content),
      };
    }
    // A single trace-only assistant row is not folded into a work block, but
    // it is still activity: group it with the notice or lifecycle row beside it.
    if (isWorkOnlyMessage(item.message)) return workSignal([item.message]);
  }
  if (item.kind === 'marker' && isCompactMarker(item.marker)) {
    return { kind: 'marker', markerKind: item.marker.kind };
  }
  return null;
}

export function summarizeActivityBlocks(blocks: TimelineBlock[]) {
  return summarizeActivity(
    blocks
      .map((block) => blockActivitySignal(block))
      .filter((signal): signal is ActivitySignal => signal !== null),
  );
}

/** A user turn opens a new run segment. */
export function isUserBlock(block: TimelineBlock): boolean {
  return block.kind === 'item' && block.item.kind === 'message' && block.item.message.role === 'user';
}

/** The assistant message that closes a segment: it carries the answer text. */
export function isAnswerBlock(block: TimelineBlock): boolean {
  return (
    block.kind === 'item' &&
    block.item.kind === 'message' &&
    block.item.message.role === 'assistant' &&
    messageAnswerText(block.item.message).length > 0
  );
}

export function absoluteIn(root: string | null, path: string): string {
  if (!root) return path;
  if (/^[a-zA-Z]:[\\/]/.test(path) || path.startsWith('/') || path.startsWith('\\\\')) {
    return path;
  }
  return `${root.replace(/[\\/]+$/, '')}/${path.replace(/^[\\/]+/, '')}`;
}

/** A plan event's raw task list as an ExecutionPlan, or null when empty. */
export function planFromEventList(raw: unknown, goal: string): ExecutionPlan | null {
  if (!Array.isArray(raw) || raw.length === 0) return null;
  const entries = raw.map((entry, idx) => {
    const row = (entry ?? {}) as Record<string, unknown>;
    return {
      index: typeof row.index === 'number' ? row.index : idx + 1,
      title: typeof row.title === 'string' ? row.title : `Step ${idx + 1}`,
      status: typeof row.status === 'string' ? row.status : 'pending',
      requirements: typeof row.requirements === 'string' ? row.requirements : '',
      depends: Array.isArray(row.depends)
        ? row.depends.filter((d): d is number => typeof d === 'number')
        : [],
    };
  });
  return tasksToPlan(entries, extractAttachmentDisplay(goal).text.trim() || 'Review execution plan');
}

/**
 * Merge the durable row list with the flat-history fallback (deduped by key and
 * by role/time/content), then overlay live tool rows onto their persisted
 * messages. Live rows only fill gaps: a persisted output always wins.
 */
export function mergeThreadMessages(
  flat: ThreadMessage[],
  fallbackMsgs: ThreadMessage[],
  liveTools: ThreadTool[],
  sessionIdSet: Set<string>,
): ThreadMessage[] {
  if (!flat.length) return fallbackMsgs;
  const keys = new Set(flat.map((message) => message.key));
  const seen = new Set(flat.map((message) => `${message.role}\u0000${message.ts}\u0000${message.content}`));
  const visible = fallbackMsgs.length
    ? [
        ...flat,
        ...fallbackMsgs.filter((message) =>
          !keys.has(message.key) && !seen.has(`${message.role}\u0000${message.ts}\u0000${message.content}`),
        ),
      ].sort((a, b) => a.ts - b.ts)
    : flat;
  if (!liveTools.length) return visible;
  const liveById = new Map(liveTools.map((tool) => [tool.id, tool]));
  const belongsToThread = (key: string) =>
    sessionIdSet.has(key.slice(0, Math.max(0, key.indexOf(':'))));
  return visible.map((message) => {
    if (
      !belongsToThread(message.key) ||
      !Array.isArray(message.tools) ||
      message.tools.length === 0
    ) {
      return message;
    }
    return {
      ...message,
      tools: message.tools.map((tool) => {
        const live = tool.id ? liveById.get(tool.id) : undefined;
        return live && !tool.output ? { ...tool, ...live, input: live.input ?? tool.input } : tool;
      }),
    };
  });
}

/**
 * User-prompt bars for the minimap. The reply is read from the slice between
 * this prompt and the next one rather than a global key map, so a reordered or
 * multi-session transcript cannot attach the wrong answer.
 */
export function buildMinimapMessages(
  messages: ThreadMessage[],
): { key: string; text: string; reply?: string; timestamp: number }[] {
  return messages.flatMap((message, index) => {
    if (message.role !== 'user') return [];
    const text = (message.content || '').replace(/\s+/g, ' ').trim();
    if (!text) return [];
    const nextUser = messages.findIndex(
      (candidate, candidateIndex) => candidateIndex > index && candidate.role === 'user',
    );
    const end = nextUser === -1 ? messages.length : nextUser;
    const replyMessage = messages
      .slice(index + 1, end)
      .find((candidate) => candidate.role === 'assistant' && messageAnswerText(candidate).trim());
    const reply = replyMessage
      ? messageAnswerText(replyMessage).replace(/\s+/g, ' ').slice(0, 320)
      : undefined;
    return [{ key: message.key, text, reply, timestamp: message.ts }];
  });
}

/**
 * Messages and state markers share one timeline. Sorting by timestamp is
 * enough because both are recorded at the moment they happen; a marker is
 * never back-dated.
 */
export function buildTimeline(
  messages: ThreadMessage[],
  markers: ThreadMarker[],
  threadCheckpoints: ThreadCheckpoint[],
  runStatusRows: RunStatusRow[],
): TimelineItem[] {
  const items: TimelineItem[] = messages.map((message) => ({
    kind: 'message',
    key: `msg:${message.key}`,
    ts: message.ts,
    message,
  }));
  for (const marker of markers) {
    items.push({
      kind: 'marker',
      key: `mark:${marker.id}`,
      ts: marker.created_at_ms,
      marker,
    });
  }
  for (const checkpoint of threadCheckpoints) {
    if (checkpoint.changed_files <= 0) continue;
    items.push({
      kind: 'workspace',
      key: `ckpt:${checkpoint.id}`,
      ts: checkpoint.created_at_ms,
      checkpoint,
    });
  }
  for (const run of runStatusRows) {
    items.push({
      kind: 'run',
      key: `run:${run.sessionId}`,
      ts: run.ts,
      run,
    });
  }
  return items.sort((a, b) => a.ts - b.ts);
}

/**
 * Fold consecutive trace-only assistant turns into one work block. A block
 * with a single one-call turn is left alone: the ordinary tool line is already
 * the right density. Anything longer becomes one summary line.
 */
export function foldTimelineBlocks(timeline: TimelineItem[]): TimelineBlock[] {
  const blocks: TimelineBlock[] = [];
  let pending: ThreadMessage[] = [];
  const flush = () => {
    if (pending.length === 0) return;
    const first = pending[0];
    const toolCount = pending.reduce((total, message) => total + messageTools(message).length, 0);
    if (pending.length === 1 && toolCount <= 1) {
      blocks.push({
        kind: 'item',
        key: `msg:${first.key}`,
        item: { kind: 'message', key: `msg:${first.key}`, ts: first.ts, message: first },
      });
    } else {
      blocks.push({
        kind: 'work',
        key: `work:${first.key}`,
        messages: pending,
      });
    }
    pending = [];
  };
  for (const item of timeline) {
    if (item.kind === 'message' && isWorkOnlyMessage(item.message)) {
      pending.push(item.message);
      continue;
    }
    flush();
    blocks.push({ kind: 'item', key: item.key, item });
  }
  flush();
  return blocks;
}
