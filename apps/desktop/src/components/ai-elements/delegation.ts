/**
 * Pure helpers for delegated worker calls (`delegate`, `delegate_task`) and
 * the Code Mode batch swarm scheduler (`swarm_batch`, `haru.swarm`).
 *
 * The transcript used to draw one full ORBIT worker card per call, so a swarm
 * of twenty-plus delegations buried the answer. Delegation rows now collapse
 * into one minimal disclosure with accurate counts; these helpers resolve each
 * worker against the live run store and the supervision board without any
 * React or store dependency so they can be unit tested directly.
 *
 * Batch contract: `docs/ALEPH_SWARMS.md` and
 * `src-tauri/src/agent_tools/code_mode_swarm.rs`. The scheduler's status /
 * results snapshots are `{ batch_id, key, status, concurrency, max_retries,
 * counts: { total, queued, running, done, failed, cancelled }, items: [{ index,
 * id, title, kind, state, attempts, task_id, dispatch_id, sub_agent_id,
 * summary?, error?, changed_files?, updated_at_ms }] }`. Inside Code Mode the
 * same snapshot reaches the transcript as printed JSON in the `code_mode` tool
 * output (and, when a canonical `swarm_batch` call is recorded directly, as the
 * tool result itself).
 */

export type DelegateStatus =
  | 'running'
  | 'dispatched'
  | 'paused'
  | 'queued'
  | 'done'
  | 'failed'
  | 'cancelled';

/** More than this many workers in one disclosure is labelled an explicit Swarm. */
export const SWARM_WORKER_THRESHOLD = 20;

export interface DelegateToolLike {
  id?: string;
  sessionId?: string;
  name: string;
  status: string;
  input?: Record<string, unknown>;
  output?: string;
  startedAt?: number;
  endedAt?: number;
  subModel?: string;
}

export interface DelegateFinding {
  type?: string;
  description?: string;
  file?: string;
  details?: string;
}

export interface DelegateWorker {
  key: string;
  index: number;
  toolName: string;
  toolState: 'running' | 'ok' | 'error';
  goal: string;
  role: string;
  model?: string;
  workerId?: string;
  taskId?: string;
  dispatchId?: string;
  statusHint?: string;
  startedAt?: number;
  endedAt?: number;
  summary?: string;
  error?: string;
  changedFiles: string[];
  findings: DelegateFinding[];
  outputText?: string;
  structured: boolean;
  /** Set for workers that came from a batch swarm snapshot. */
  fromBatch?: boolean;
  batchId?: string;
  batchKey?: string;
  batchStatus?: string;
  batchConcurrency?: number;
  batchMaxRetries?: number;
  itemId?: string;
  attempts?: number;
}

export interface LiveRunLike {
  id: string;
  goal?: string;
  kind?: string;
  status: string;
  currentTool?: string;
  currentFile?: string;
  turnsUsed?: number;
  timeMs?: number;
  summary?: string;
  error?: string;
  modifiedFiles?: string[];
  findings?: DelegateFinding[];
  parentSessionId?: string;
  startedAt?: number;
}

export interface DispatchLike {
  id: string;
  task_id: string;
  sub_agent_id: string;
  worktree?: string | null;
  status: string;
  started_at_ms?: number;
  ended_at_ms?: number | null;
  summary?: string | null;
  error?: string | null;
  changed_files?: string[];
}

export interface TaskLike {
  id: string;
  title: string;
  description: string;
  kind: string;
  status: string;
  worktree?: string | null;
  updated_at_ms?: number;
}

export interface MessageLike {
  id: string;
  task_id: string;
  dispatch_id?: string | null;
  kind: string;
  body: string;
  created_at_ms?: number;
}

/** Broad delegation matcher used for tool classification. */
export function isDelegateToolName(name: string): boolean {
  return /delegate|swarm|sub[_-]?agent/i.test(name);
}

/** True only for calls that spawn one delegated worker (not DAG control). */
export function isDelegationWorkerTool(name: string): boolean {
  const lower = name.trim().toLowerCase();
  return (
    lower === 'delegate' ||
    lower === 'delegate_task' ||
    lower.includes('sub_agent') ||
    lower.includes('subagent')
  );
}

/** Canonical Code Mode batch scheduler tool names. */
export function isSwarmBatchTool(name: string): boolean {
  const lower = name.trim().toLowerCase();
  return lower === 'swarm_batch' || lower === 'haru.swarm';
}

export function isCodeModeTool(name: string): boolean {
  return name.trim().toLowerCase() === 'code_mode';
}

/**
 * Large tool results are wrapped as `{ok, original_chars, output}` by the
 * router, and a routed result can carry a second envelope inside `output`
 * (`{haru_tool_result, output, outcome}`). A JSON-encoded payload can also be
 * stringified once more. Unwrap every layer so a fenced widget in the result
 * is not left as escaped JSON text.
 */
export function unwrapToolOutput(raw: string, depth = 0): string {
  if (depth > 4) return raw;
  const trimmed = raw.trim();
  if (!trimmed) return raw;
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return raw;
  }
  if (typeof parsed === 'string') {
    if (parsed === raw) return raw;
    return unwrapToolOutput(parsed, depth + 1);
  }
  const rec = asRecord(parsed);
  if (!rec) return raw;
  const output = rec.output;
  const isEnvelope =
    typeof rec.original_chars === 'number' ||
    rec.ok === true ||
    rec.haru_tool_result === true;
  if (typeof output === 'string' && isEnvelope) {
    const inner = unwrapToolOutput(output, depth + 1);
    return rec.truncated === true ? `${inner}\n… output truncated` : inner;
  }
  if (isEnvelope && output !== undefined && typeof output !== 'string') {
    // The inner envelope/object arrived as JSON, not text.
    return unwrapToolOutput(JSON.stringify(output), depth + 1);
  }
  return raw;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function tryParseObject(value: string): Record<string, unknown> | null {
  try {
    return asRecord(JSON.parse(value));
  } catch {
    return null;
  }
}

function firstString(input: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const value = input[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return '';
}

function readString(source: Record<string, unknown> | null, keys: string[]): string | undefined {
  if (!source) return undefined;
  for (const key of keys) {
    const value = source[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return undefined;
}

function readStringList(source: Record<string, unknown> | null, keys: string[]): string[] {
  if (!source) return [];
  for (const key of keys) {
    const value = source[key];
    if (Array.isArray(value)) {
      return value.filter((entry): entry is string => typeof entry === 'string' && entry.trim().length > 0);
    }
  }
  return [];
}

function readFindings(source: Record<string, unknown> | null): DelegateFinding[] {
  if (!source || !Array.isArray(source.findings)) return [];
  const out: DelegateFinding[] = [];
  for (const entry of source.findings) {
    const row = asRecord(entry);
    if (!row) continue;
    out.push({
      type: readString(row, ['finding_type', 'type']),
      description: readString(row, ['description', 'summary']),
      file: readString(row, ['file', 'path']),
      details: readString(row, ['details', 'detail']),
    });
  }
  return out;
}

export interface DelegateResultFields {
  workerId?: string;
  taskId?: string;
  dispatchId?: string;
  status?: string;
  summary?: string;
  error?: string;
  changedFiles: string[];
  findings: DelegateFinding[];
  text?: string;
  structured: boolean;
}

/** Read the structured fields a delegate result carries, if any. */
export function parseDelegateResult(raw?: string): DelegateResultFields {
  const empty: DelegateResultFields = { changedFiles: [], findings: [], structured: false };
  if (!raw) return empty;
  const text = unwrapToolOutput(raw);
  const outer = tryParseObject(text);
  // Router wrappers occasionally nest the real JSON in `output` without the
  // original_chars envelope.
  const inner = outer && typeof outer.output === 'string' ? tryParseObject(outer.output) : null;
  const source = inner ?? outer;
  if (!source) {
    return { ...empty, text };
  }
  const result = asRecord(source.result) ?? source;
  return {
    workerId: readString(source, ['sub_agent_id']) ?? readString(result, ['sub_agent_id']),
    taskId: readString(source, ['task_id']) ?? readString(result, ['task_id']),
    dispatchId: readString(source, ['dispatch_id']) ?? readString(result, ['dispatch_id']),
    status: readString(source, ['status']) ?? readString(result, ['status']),
    summary: readString(source, ['summary']) ?? readString(result, ['summary']),
    error: readString(source, ['error']) ?? readString(result, ['error']),
    changedFiles: [
      ...readStringList(source, ['changed_files', 'modified_files', 'files']),
      ...readStringList(result, ['changed_files', 'modified_files', 'files']),
    ].filter((file, index, list) => list.indexOf(file) === index),
    findings: [...readFindings(source), ...readFindings(result)],
    text,
    structured: true,
  };
}

export function toolStateOf(tool: Pick<DelegateToolLike, 'status' | 'output'>): 'running' | 'ok' | 'error' {
  if (tool.status === 'running' || tool.status === 'started') return 'running';
  if (tool.status === 'error' || tool.status === 'failed') return 'error';
  if (typeof tool.output === 'string' && tool.output.startsWith('Tool error:')) return 'error';
  return 'ok';
}

export function buildDelegateWorker(tool: DelegateToolLike, index = 0): DelegateWorker {
  const input = tool.input ?? {};
  const parsed = parseDelegateResult(tool.output);
  const goal =
    firstString(input, ['task', 'prompt', 'goal', 'description', 'objective', 'title']) ||
    parsed.summary ||
    tool.name;
  const role =
    firstString(input, ['kind', 'role']) ||
    (tool.name.includes('pr') ? 'PR Reviewer' : tool.name.includes('bug') ? 'Bug Hunter' : 'worker');
  const model = firstString(input, ['model']) || tool.subModel || undefined;
  const toolState = toolStateOf(tool);
  const outputError =
    parsed.error ??
    (parsed.text && parsed.text.startsWith('Tool error:') ? parsed.text.slice('Tool error:'.length).trim() : undefined);
  return {
    key: tool.id ?? `${tool.name}:${index}`,
    index,
    toolName: tool.name,
    toolState,
    goal,
    role,
    model,
    workerId: parsed.workerId,
    taskId: parsed.taskId,
    dispatchId: parsed.dispatchId,
    statusHint: parsed.status?.toLowerCase(),
    startedAt: tool.startedAt,
    endedAt: tool.endedAt,
    summary: parsed.summary,
    error: outputError,
    changedFiles: parsed.changedFiles,
    findings: parsed.findings,
    outputText: parsed.text,
    structured: parsed.structured,
  };
}

// ── Batch swarm snapshots (docs/ALEPH_SWARMS.md) ─────────────────────────────

export interface SwarmCounts {
  total: number;
  queued: number;
  running: number;
  done: number;
  failed: number;
  cancelled: number;
}

export interface SwarmBatchItemShape {
  index?: number;
  id?: string;
  title?: string;
  task?: string;
  kind?: string;
  state?: string;
  attempts?: number;
  task_id?: string;
  dispatch_id?: string;
  sub_agent_id?: string;
  summary?: string;
  error?: string;
  changed_files?: string[];
  updated_at_ms?: number;
}

export interface SwarmBatchSnapshot {
  batchId?: string;
  key?: string;
  status?: string;
  concurrency?: number;
  maxRetries?: number;
  counts?: SwarmCounts;
  items: SwarmBatchItemShape[];
  hasResults: boolean;
}

function numField(source: Record<string, unknown> | null, key: string): number | undefined {
  if (!source) return undefined;
  const value = source[key];
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined;
}

function parseSwarmCounts(source: Record<string, unknown> | null): SwarmCounts | undefined {
  if (!source) return undefined;
  const raw = asRecord(source.counts);
  if (!raw) return undefined;
  const queued = numField(raw, 'queued');
  const running = numField(raw, 'running');
  const done = numField(raw, 'done');
  const failed = numField(raw, 'failed');
  const cancelled = numField(raw, 'cancelled');
  const total = numField(raw, 'total');
  // Require at least one item-state bucket so arbitrary `{counts:{total}}`
  // JSON is never mistaken for a batch snapshot.
  if (
    queued === undefined &&
    running === undefined &&
    done === undefined &&
    failed === undefined &&
    cancelled === undefined
  ) {
    return undefined;
  }
  const counts: SwarmCounts = {
    total: total ?? 0,
    queued: queued ?? 0,
    running: running ?? 0,
    done: done ?? 0,
    failed: failed ?? 0,
    cancelled: cancelled ?? 0,
  };
  if (total === undefined) {
    counts.total = counts.queued + counts.running + counts.done + counts.failed + counts.cancelled;
  }
  return counts;
}

function parseSwarmItem(entry: unknown, index: number): SwarmBatchItemShape | null {
  const row = asRecord(entry);
  if (!row) return null;
  const state = readString(row, ['state']);
  if (!state) return null;
  return {
    index: typeof row.index === 'number' && Number.isFinite(row.index) ? row.index : index,
    id: readString(row, ['id']),
    title: readString(row, ['title']),
    task: readString(row, ['task']),
    kind: readString(row, ['kind']),
    state,
    attempts: typeof row.attempts === 'number' && Number.isFinite(row.attempts) ? row.attempts : undefined,
    task_id: readString(row, ['task_id']),
    dispatch_id: readString(row, ['dispatch_id']),
    sub_agent_id: readString(row, ['sub_agent_id']),
    summary: readString(row, ['summary']),
    error: readString(row, ['error']),
    changed_files: readStringList(row, ['changed_files', 'modified_files']),
    updated_at_ms:
      typeof row.updated_at_ms === 'number' && Number.isFinite(row.updated_at_ms)
        ? row.updated_at_ms
        : undefined,
  };
}

function snapshotFromRecord(record: Record<string, unknown> | null): SwarmBatchSnapshot | null {
  if (!record) return null;
  // `list` returns `{ batches: [...] }`; that is not one batch's workers.
  if (Array.isArray(record.batches)) return null;
  const rawItems = Array.isArray(record.items) ? record.items : [];
  const items: SwarmBatchItemShape[] = [];
  for (let i = 0; i < rawItems.length; i += 1) {
    const item = parseSwarmItem(rawItems[i], i);
    if (item) items.push(item);
  }
  const counts = parseSwarmCounts(record);
  // A snapshot needs either a counts table or a list of stateful items; this
  // keeps unrelated JSON printed by a script from being mistaken for a batch.
  if (items.length === 0 && !counts) return null;
  const derivedCounts: SwarmCounts | undefined = counts ?? {
    total: items.length,
    queued: items.filter((item) => item.state === 'queued').length,
    running: items.filter((item) => item.state === 'running').length,
    done: items.filter((item) => item.state === 'done').length,
    failed: items.filter((item) => item.state === 'failed').length,
    cancelled: items.filter((item) => item.state === 'cancelled').length,
  };
  const hasResults = rawItems.some((entry) => {
    const row = asRecord(entry);
    return Boolean(row && ('summary' in row || 'error' in row || 'changed_files' in row));
  });
  return {
    batchId: readString(record, ['batch_id', 'batchId']),
    key: readString(record, ['key']),
    status: readString(record, ['status']),
    concurrency: numField(record, 'concurrency'),
    maxRetries: numField(record, 'max_retries'),
    counts: derivedCounts,
    items,
    hasResults,
  };
}

/** Parse one JSON value (string or object) as a batch snapshot. */
export function parseSwarmBatchSnapshot(value: unknown): SwarmBatchSnapshot | null {
  if (typeof value === 'string') {
    const text = unwrapToolOutput(value);
    const outer = tryParseObject(text);
    if (!outer) return null;
    const nested = typeof outer.output === 'string' ? tryParseObject(outer.output) : null;
    const direct = snapshotFromRecord(outer);
    if (direct) return direct;
    if (nested) return snapshotFromRecord(nested);
    const result = asRecord(outer.result);
    return snapshotFromRecord(result);
  }
  return snapshotFromRecord(asRecord(value));
}

/** Index of the `}` closing the object that starts at `start`, or -1. */
function objectEnd(text: string, start: number): number {
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = start; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (ch === '\\') escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') inString = true;
    else if (ch === '{') depth += 1;
    else if (ch === '}') {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return -1;
}

/** Extract every balanced `{...}` JSON object from mixed script output. */
function extractJsonObjects(text: string): Record<string, unknown>[] {
  const out: Record<string, unknown>[] = [];
  let attempts = 0;
  for (let start = text.indexOf('{'); start !== -1 && attempts < 400; start = text.indexOf('{', start + 1)) {
    attempts += 1;
    const end = objectEnd(text, start);
    if (end === -1) continue;
    const parsed = tryParseObject(text.slice(start, end + 1));
    if (parsed) {
      out.push(parsed);
      start = end; // skip nested objects already consumed
    }
  }
  return out;
}

function stringField(text: string, key: string): string | undefined {
  const match = new RegExp(`"${key}"\\s*:\\s*"((?:[^"\\\\]|\\\\.)*)"`).exec(text);
  if (!match) return undefined;
  try {
    return (JSON.parse(`"${match[1]}"`) as string).trim() || undefined;
  } catch {
    return match[1].trim() || undefined;
  }
}

function numberField(text: string, key: string): number | undefined {
  const match = new RegExp(`"${key}"\\s*:\\s*(\\d+)`).exec(text);
  if (!match) return undefined;
  const value = Number(match[1]);
  return Number.isFinite(value) ? value : undefined;
}

/**
 * Read a snapshot object that was cut off mid-stream. Code Mode bounds each
 * unprinted call result, so a large batch's header and counts arrive complete
 * while its `items` array is truncated. Counts stay authoritative; item rows
 * are kept only when every item made it through the cut.
 */
function parseSnapshotPrefix(fragment: string): SwarmBatchSnapshot | null {
  const start = fragment.indexOf('{');
  if (start === -1) return null;
  const text = fragment.slice(start);
  if (!/"batch_id"\s*:/.test(text)) return null;
  const countsIndex = text.search(/"counts"\s*:\s*\{/);
  let counts: SwarmCounts | undefined;
  if (countsIndex !== -1) {
    const open = text.indexOf('{', countsIndex);
    const close = objectEnd(text, open);
    if (close !== -1) {
      counts = parseSwarmCounts({ counts: tryParseObject(text.slice(open, close + 1)) });
    }
  }
  const items: SwarmBatchItemShape[] = [];
  const itemsIndex = text.search(/"items"\s*:\s*\[/);
  if (itemsIndex !== -1) {
    let cursor = text.indexOf('[', itemsIndex) + 1;
    for (;;) {
      const open = text.indexOf('{', cursor);
      if (open === -1) break;
      const close = objectEnd(text, open);
      if (close === -1) break;
      const item = parseSwarmItem(tryParseObject(text.slice(open, close + 1)), items.length);
      if (item) items.push(item);
      cursor = close + 1;
    }
  }
  if (items.length === 0 && !counts) return null;
  const complete = counts ? items.length >= counts.total : false;
  const kept = counts ? (complete ? items : []) : items;
  return {
    batchId: stringField(text, 'batch_id'),
    key: stringField(text, 'key'),
    status: stringField(text, 'status'),
    concurrency: numberField(text, 'concurrency'),
    maxRetries: numberField(text, 'max_retries'),
    counts,
    items: kept,
    hasResults: kept.some(
      (item) =>
        item.summary !== undefined ||
        item.error !== undefined ||
        (item.changed_files?.length ?? 0) > 0,
    ),
  };
}

/** Salvage snapshots from results the call table truncated mid-object. */
function salvageSnapshots(text: string): SwarmBatchSnapshot[] {
  const out: SwarmBatchSnapshot[] = [];
  const pattern = /\{\s*"batch_id"\s*:/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text))) {
    const start = match.index;
    const next = text.indexOf('\n- [', start);
    const fragment = text.slice(start, next === -1 ? text.length : next);
    const snapshot = parseSnapshotPrefix(fragment);
    if (snapshot) out.push(snapshot);
    if (next === -1) break;
    pattern.lastIndex = next;
  }
  return out;
}

/**
 * Read batch snapshots from a tool result: either the canonical `swarm_batch`
 * JSON result, or snapshots printed inside a `code_mode` script's output.
 */
export function parseSwarmBatchOutput(raw?: string): SwarmBatchSnapshot[] {
  if (!raw) return [];
  const text = unwrapToolOutput(raw);
  const whole = tryParseObject(text);
  if (whole) {
    const snapshot = parseSwarmBatchSnapshot(whole);
    if (snapshot) return [snapshot];
    if (typeof whole.output === 'string') {
      const nested = snapshotFromRecord(tryParseObject(whole.output));
      if (nested) return [nested];
    }
    if (Array.isArray(whole.batches)) return [];
  }
  const snapshots: SwarmBatchSnapshot[] = [];
  for (const object of extractJsonObjects(text)) {
    const snapshot = snapshotFromRecord(object);
    if (snapshot) snapshots.push(snapshot);
  }
  for (const salvaged of salvageSnapshots(text)) {
    const identity = salvaged.batchId ?? salvaged.key;
    const duplicate = identity
      ? snapshots.some((snapshot) => (snapshot.batchId ?? snapshot.key) === identity)
      : false;
    if (!duplicate) snapshots.push(salvaged);
  }
  return snapshots;
}

function itemIdentity(item: SwarmBatchItemShape, index: number): string {
  return item.id || `#${item.index ?? index}`;
}

/**
 * Merge status/results snapshots of the same batch in chronological order:
 * the newest state wins, while result fields (summary/error/changed_files)
 * from an earlier results snapshot survive a later status poll that omits
 * them. Items stay in first-seen order.
 */
export function mergeSwarmBatchSnapshots(snapshots: readonly SwarmBatchSnapshot[]): SwarmBatchSnapshot | null {
  if (snapshots.length === 0) return null;
  const ordered: SwarmBatchItemShape[] = [];
  const byId = new Map<string, SwarmBatchItemShape>();
  let merged: SwarmBatchSnapshot = {
    items: [],
    hasResults: false,
  };
  for (const snapshot of snapshots) {
    merged = {
      batchId: snapshot.batchId ?? merged.batchId,
      key: snapshot.key ?? merged.key,
      status: snapshot.status ?? merged.status,
      concurrency: snapshot.concurrency ?? merged.concurrency,
      maxRetries: snapshot.maxRetries ?? merged.maxRetries,
      counts: snapshot.counts ?? merged.counts,
      items: merged.items,
      hasResults: merged.hasResults || snapshot.hasResults,
    };
    for (let index = 0; index < snapshot.items.length; index += 1) {
      const incoming = snapshot.items[index];
      const id = itemIdentity(incoming, index);
      const existing = byId.get(id);
      if (!existing) {
        const copy: SwarmBatchItemShape = { ...incoming };
        byId.set(id, copy);
        ordered.push(copy);
        continue;
      }
      existing.index = incoming.index ?? existing.index;
      existing.id = incoming.id ?? existing.id;
      existing.title = incoming.title ?? existing.title;
      existing.task = incoming.task ?? existing.task;
      existing.kind = incoming.kind ?? existing.kind;
      existing.state = incoming.state ?? existing.state;
      existing.attempts = incoming.attempts ?? existing.attempts;
      existing.task_id = incoming.task_id ?? existing.task_id;
      existing.dispatch_id = incoming.dispatch_id ?? existing.dispatch_id;
      existing.sub_agent_id = incoming.sub_agent_id ?? existing.sub_agent_id;
      existing.summary = incoming.summary ?? existing.summary;
      existing.error = incoming.error ?? existing.error;
      if (incoming.changed_files && incoming.changed_files.length > 0) {
        existing.changed_files = incoming.changed_files;
      }
      existing.updated_at_ms = incoming.updated_at_ms ?? existing.updated_at_ms;
    }
  }
  merged.items = ordered;
  return merged;
}

function batchItemStatus(state?: string): string | undefined {
  const lower = state?.trim().toLowerCase();
  if (!lower) return undefined;
  if (lower === 'done' || lower === 'completed' || lower === 'success') return 'done';
  if (lower === 'failed' || lower === 'error') return 'failed';
  if (lower === 'cancelled' || lower === 'canceled') return 'cancelled';
  if (lower === 'queued' || lower === 'pending') return 'queued';
  if (lower === 'running' || lower === 'retrying') return 'running';
  return lower;
}

/** Turn one merged batch snapshot into worker entries for the disclosure. */
export function swarmSnapshotToWorkers(
  snapshot: SwarmBatchSnapshot,
  toolName = 'swarm_batch',
): DelegateWorker[] {
  const batchTag = snapshot.batchId ?? snapshot.key ?? 'batch';
  return snapshot.items.flatMap((item, index) => {
    const state = batchItemStatus(item.state);
    if (!state) return [];
    const ordinal = item.index ?? index;
    const itemId = item.id ?? `#${ordinal + 1}`;
    return [{
      key: `swarm:${batchTag}:${itemId}`,
      index: ordinal,
      toolName,
      toolState: 'ok' as const,
      goal: item.title || item.task || itemId,
      role: item.kind || 'worker',
      statusHint: state,
      workerId: item.sub_agent_id,
      taskId: item.task_id,
      dispatchId: item.dispatch_id,
      summary: item.summary,
      error: item.error,
      changedFiles: item.changed_files ?? [],
      findings: [],
      structured: true,
      fromBatch: true,
      batchId: snapshot.batchId,
      batchKey: snapshot.key,
      batchStatus: snapshot.status,
      batchConcurrency: snapshot.concurrency,
      batchMaxRetries: snapshot.maxRetries,
      itemId,
      attempts: item.attempts,
    }];
  });
}

export interface DelegationExpansion {
  entries: Array<{ tool: DelegateToolLike; worker: DelegateWorker }>;
  /** Merged snapshot of the primary batch in the group, if any. */
  batch?: SwarmBatchSnapshot;
  /** Counts of a counts-only batch (no item rows were present in the output). */
  batchCounts?: SwarmCounts;
}

/**
 * Expand grouped tool calls into worker entries. Direct `delegate` /
 * `delegate_task` calls become one worker each; `swarm_batch` results and
 * `code_mode` outputs carrying batch snapshots become one worker per batch
 * item, with snapshots of the same batch merged across calls.
 */
export function expandDelegationTools(tools: readonly DelegateToolLike[]): DelegationExpansion {
  type Slot =
    | { kind: 'single'; tool: DelegateToolLike; worker: DelegateWorker }
    | { kind: 'batch'; id: string; toolName: string; firstTool: DelegateToolLike; snapshots: SwarmBatchSnapshot[] };
  const slots: Slot[] = [];
  const batchSlots = new Map<string, Extract<Slot, { kind: 'batch' }>>();

  tools.forEach((tool, index) => {
    const name = tool.name.trim().toLowerCase();
    if (isSwarmBatchTool(name) || isCodeModeTool(name)) {
      const snapshots = parseSwarmBatchOutput(tool.output);
      if (snapshots.length > 0) {
        for (const snapshot of snapshots) {
          const id = snapshot.batchId || snapshot.key || 'anonymous';
          let slot = batchSlots.get(id);
          if (!slot) {
            slot = { kind: 'batch', id, toolName: tool.name, firstTool: tool, snapshots: [] };
            batchSlots.set(id, slot);
            slots.push(slot);
          }
          slot.snapshots.push(snapshot);
          slot.toolName = tool.name;
        }
        return;
      }
      // A swarm_batch call without a snapshot (list op, validation error) or a
      // code_mode script that printed no batch JSON stays a normal tool line.
      return;
    }
    if (isDelegationWorkerTool(name)) {
      slots.push({ kind: 'single', tool, worker: buildDelegateWorker(tool, index) });
    }
  });

  const entries: DelegationExpansion['entries'] = [];
  let batch: SwarmBatchSnapshot | undefined;
  let batchCounts: SwarmCounts | undefined;
  let countsOnlyCount = 0;
  const summedCounts: SwarmCounts = { total: 0, queued: 0, running: 0, done: 0, failed: 0, cancelled: 0 };
  for (const slot of slots) {
    if (slot.kind === 'single') {
      entries.push({ tool: slot.tool, worker: slot.worker });
      continue;
    }
    const merged = mergeSwarmBatchSnapshots(slot.snapshots);
    if (!merged) continue;
    if (!batch) batch = merged;
    const workers = swarmSnapshotToWorkers(merged, slot.toolName);
    if (workers.length > 0) {
      for (const worker of workers) entries.push({ tool: slot.firstTool, worker });
      continue;
    }
    if (merged.counts) {
      countsOnlyCount += 1;
      summedCounts.total += merged.counts.total;
      summedCounts.queued += merged.counts.queued;
      summedCounts.running += merged.counts.running;
      summedCounts.done += merged.counts.done;
      summedCounts.failed += merged.counts.failed;
      summedCounts.cancelled += merged.counts.cancelled;
    }
  }
  if (countsOnlyCount > 0) batchCounts = summedCounts;
  return { entries, batch, batchCounts };
}

/** True when a transcript tool event belongs in a grouped worker disclosure. */
export function isDelegationSourceTool(tool: Pick<DelegateToolLike, 'name' | 'output'>): boolean {
  if (isDelegationWorkerTool(tool.name)) return true;
  if (isSwarmBatchTool(tool.name) || isCodeModeTool(tool.name)) {
    return parseSwarmBatchOutput(tool.output).length > 0;
  }
  return false;
}

/**
 * Match a transcript delegation to its live run. An explicit `sub_agent_id`
 * is authoritative; only an old result without one may match by exact goal.
 */
export function matchLiveRun(
  worker: DelegateWorker,
  tool: Pick<DelegateToolLike, 'sessionId' | 'startedAt'>,
  runs: readonly LiveRunLike[],
): LiveRunLike | undefined {
  if (worker.workerId) return runs.find((run) => run.id === worker.workerId);
  if (worker.toolState !== 'running' || !tool.sessionId || !worker.goal) return undefined;
  const matches = runs.filter(
    (run) =>
      run.parentSessionId === tool.sessionId &&
      (run.goal ?? '').trim() === worker.goal.trim() &&
      (!tool.startedAt || (run.startedAt ?? 0) >= tool.startedAt),
  );
  return matches.length === 1 ? matches[0] : undefined;
}

export interface ResolvedStatus {
  status: DelegateStatus;
  label: string;
}

/**
 * Resolve one worker's state from live > supervision > the tool/batch result
 * itself. A dispatched background worker is never reported as done without an
 * authoritative terminal record.
 */
export function resolveDelegateStatus(
  worker: DelegateWorker,
  live?: LiveRunLike,
  dispatch?: Pick<DispatchLike, 'status'>,
): ResolvedStatus {
  if (live) {
    const status = (live.status ?? '').toLowerCase();
    if (status === 'pending' || status === 'queued') return { status: 'queued', label: 'Queued' };
    if (status === 'retrying') return { status: 'running', label: 'Retrying' };
    if (status === 'failed' || status === 'error') return { status: 'failed', label: 'Failed' };
    if (status === 'completed' || status === 'done' || status === 'success') return { status: 'done', label: 'Done' };
    return {
      status: 'running',
      label: `Running${live.currentTool ? ` · ${live.currentTool}` : ''}`,
    };
  }
  if (dispatch) {
    const status = (dispatch.status ?? '').toLowerCase();
    if (status === 'paused') return { status: 'paused', label: 'Paused' };
    if (status === 'failed' || status === 'error') return { status: 'failed', label: 'Failed' };
    if (status === 'completed' || status === 'done' || status === 'success') return { status: 'done', label: 'Done' };
    return { status: 'running', label: 'Running' };
  }
  if (worker.toolState === 'error' || worker.error) return { status: 'failed', label: 'Failed' };
  if (worker.toolState === 'running') return { status: 'running', label: 'Running' };
  if (worker.statusHint === 'failed' || worker.statusHint === 'error') return { status: 'failed', label: 'Failed' };
  if (worker.statusHint === 'paused') return { status: 'paused', label: 'Paused' };
  if (worker.statusHint === 'cancelled' || worker.statusHint === 'canceled') {
    return { status: 'cancelled', label: 'Cancelled' };
  }
  if (worker.statusHint === 'queued' || worker.statusHint === 'pending') {
    return { status: 'queued', label: 'Queued' };
  }
  if (
    worker.statusHint === 'completed' ||
    worker.statusHint === 'done' ||
    worker.statusHint === 'success'
  ) {
    return { status: 'done', label: 'Done' };
  }
  if (worker.statusHint === 'running') {
    return worker.fromBatch
      ? { status: 'running', label: 'Running' }
      : { status: 'dispatched', label: 'Dispatched' };
  }
  if (worker.toolName === 'delegate_task' && worker.toolState === 'ok' && !worker.error) {
    return { status: 'dispatched', label: 'Dispatched' };
  }
  return { status: 'done', label: 'Done' };
}

export interface DelegationSummary {
  total: number;
  running: number;
  paused: number;
  queued: number;
  done: number;
  failed: number;
  cancelled: number;
  verb: 'Delegating' | 'Delegated';
  meta: string;
  /** Explicit Swarm label applies above {@link SWARM_WORKER_THRESHOLD} workers. */
  isSwarm: boolean;
}

interface SummaryBuckets {
  running: number;
  paused: number;
  queued: number;
  done: number;
  failed: number;
  cancelled: number;
}

function buildDelegationSummary(buckets: SummaryBuckets): DelegationSummary {
  const total =
    buckets.running + buckets.paused + buckets.queued + buckets.done + buckets.failed + buckets.cancelled;
  const active = buckets.running + buckets.paused + buckets.queued;
  const parts: string[] = [];
  if (buckets.running > 0) parts.push(`${buckets.running} running`);
  if (buckets.paused > 0) parts.push(`${buckets.paused} paused`);
  if (buckets.queued > 0) parts.push(`${buckets.queued} queued`);
  if (buckets.done > 0 && (active > 0 || buckets.failed > 0 || buckets.cancelled > 0)) {
    parts.push(`${buckets.done} done`);
  }
  if (buckets.failed > 0) parts.push(`${buckets.failed} failed`);
  if (buckets.cancelled > 0) parts.push(`${buckets.cancelled} cancelled`);
  if (parts.length === 0) parts.push('done');
  return {
    total,
    ...buckets,
    verb: active > 0 ? 'Delegating' : 'Delegated',
    meta: parts.join(' · '),
    isSwarm: total > SWARM_WORKER_THRESHOLD,
  };
}

/** Accurate counts for a delegation group, however many workers it holds. */
export function summarizeDelegation(statuses: readonly DelegateStatus[]): DelegationSummary {
  const buckets: SummaryBuckets = { running: 0, paused: 0, queued: 0, done: 0, failed: 0, cancelled: 0 };
  for (const status of statuses) {
    if (status === 'running' || status === 'dispatched') buckets.running += 1;
    else if (status === 'paused') buckets.paused += 1;
    else if (status === 'queued') buckets.queued += 1;
    else if (status === 'failed') buckets.failed += 1;
    else if (status === 'cancelled') buckets.cancelled += 1;
    else buckets.done += 1;
  }
  return buildDelegationSummary(buckets);
}

/** Summary for a counts-only batch snapshot (no item rows in the output). */
export function summarizeSwarmCounts(counts: SwarmCounts): DelegationSummary {
  return buildDelegationSummary({
    running: counts.running,
    paused: 0,
    queued: counts.queued,
    done: counts.done,
    failed: counts.failed,
    cancelled: counts.cancelled,
  });
}

/**
 * Add the aggregate counts of a counts-only batch to a row summary. The two
 * summaries describe different batches in one disclosure, so their buckets
 * are disjoint and can be summed.
 */
export function combineDelegationSummaries(
  rows: DelegationSummary,
  counts: DelegationSummary,
): DelegationSummary {
  return buildDelegationSummary({
    running: rows.running + counts.running,
    paused: rows.paused + counts.paused,
    queued: rows.queued + counts.queued,
    done: rows.done + counts.done,
    failed: rows.failed + counts.failed,
    cancelled: rows.cancelled + counts.cancelled,
  });
}
