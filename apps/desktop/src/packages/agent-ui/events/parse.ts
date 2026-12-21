/**
 * Parser for ARK/Core runtime events.
 *
 * Two real shapes arrive at the frontend:
 *
 * 1. the typed ARK envelope (`EventEnvelope`: `event_id`, `seq`, `ts_ms`,
 *    `scope`, `kind`, `payload`), which may be delivered directly or embedded
 *    as a Tauri payload;
 * 2. the existing bus payloads (`quality.check.completed`,
 *    `session.run.recovery`, `session.instructions.updated`, ...), which carry
 *    the payload fields at the top level plus `__haru_seq` / `__haru_ts`.
 *
 * Both normalise into {@link RuntimeEventView}. Unknown kinds are kept as a
 * bounded generic row; malformed payloads never throw.
 */

import { eventNamespaces } from '../../contracts';
import type { JsonValue, QualityGateSummary, RuntimeEventInput, RuntimeEventView, RuntimeFamily, RuntimeSeverity } from './types';

export const RUNTIME_NAMESPACES: readonly string[] = eventNamespaces;

const NAMESPACE_SET = new Set<string>(RUNTIME_NAMESPACES);

/** Registered event kind -> ARK kind. Existing runtime events normalise into
 *  the ARK registry instead of being duplicated. */
export const RUNTIME_KIND_ALIASES: Readonly<Record<string, string>> = {
  // Quality Gate (`backend/src/quality/events.rs`).
  'quality.check.started': 'quality.gate.started',
  'quality.check.completed': 'quality.gate.completed',
  'quality.violation': 'quality.finding.reported',
  // Recovery / context / memory from the harness loop.
  'session.run.recovery': 'recovery.detected',
  'session.instructions.updated': 'context.compiled',
  'session.context.snapshot': 'context.snapshot',
  'session.compaction.started': 'context.compacted',
  'session.compaction.ended': 'context.compacted',
  'session.context.truncated': 'context.truncated',
  'session.memory.updated': 'memory.stored',
  'session.memory.refreshed': 'memory.recalled',
  'agent-stream:memory_updated': 'memory.stored',
  // Agent / gateway lifecycle.
  'session.subagent.started': 'agent.spawned',
  'session.subagent.progress': 'agent.ready',
  'session.subagent.ended': 'agent.retired',
  'session.subagent.failed': 'agent.retired',
  'session.provider.waiting': 'gateway.request.started',
  'session.provider.backoff': 'gateway.request.retried',
  'session.provider.stall': 'gateway.request.retried',
  'session.provider.responded': 'gateway.request.completed',
  'session.provider.cancelled': 'gateway.request.completed',
  // Tool permission guards (not the normal tool-call trace).
  'session.tool.blocked': 'tool.permission.decided',
};

/** Namespace -> filter chip family. Every namespace appears once. */
export function runtimeFamilyOf(namespace: string): RuntimeFamily {
  switch (namespace) {
    case 'quality':
      return 'quality';
    case 'memory':
    case 'vanta':
      return 'memory';
    case 'skill':
      return 'skills';
    case 'recovery':
      return 'recovery';
    case 'tool':
    case 'codemode':
      return 'tools';
    case 'ark':
    case 'core':
    case 'agent':
    case 'mailbox':
    case 'context':
    case 'checkpoint':
    case 'gateway':
      return 'ark';
    default:
      return 'other';
  }
}

export function runtimeNamespaceOf(kind: string): string {
  const dot = kind.indexOf('.');
  return dot === -1 ? kind : kind.slice(0, dot);
}

/** Whether a kind belongs to the registered runtime namespaces. */
export function isRuntimeKind(kind: string): boolean {
  return NAMESPACE_SET.has(runtimeNamespaceOf(kind));
}

/** The kind after alias normalisation (existing bus name -> ARK kind). */
export function normalizeRuntimeKind(rawKind: string): string {
  return RUNTIME_KIND_ALIASES[rawKind] ?? rawKind;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function readString(...values: unknown[]): string | undefined {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return undefined;
}

/** A string id/hash that may arrive as a number (`revision: 12`). */
function readId(...values: unknown[]): string | undefined {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) return value.trim();
    if (typeof value === 'number' && Number.isFinite(value)) return String(value);
  }
  return undefined;
}

function readNumber(...values: unknown[]): number | undefined {
  for (const value of values) {
    if (typeof value === 'number' && Number.isFinite(value)) return value;
    if (typeof value === 'string' && value.trim() && Number.isFinite(Number(value))) return Number(value);
  }
  return undefined;
}

function readBoolean(...values: unknown[]): boolean | undefined {
  for (const value of values) {
    if (typeof value === 'boolean') return value;
  }
  return undefined;
}

function readRecord(...values: unknown[]): Record<string, unknown> | undefined {
  for (const value of values) {
    if (isRecord(value)) return value;
  }
  return undefined;
}

const MAX_STRING = 2_000;
const MAX_DEPTH = 4;
const MAX_ARRAY = 50;
const MAX_KEYS = 50;
/**
 * Total values one payload may materialise. The per-field limits alone still
 * allow a deep, wide payload to expand to (50 keys x 50 array items) per level;
 * the node budget makes the retained copy hard-bounded, which matters because
 * every runtime event ring holds hundreds of these for the window's lifetime.
 */
export const JSON_SAFE_MAX_NODES = 512;

/**
 * Bound an arbitrary value to JSON-safe data. Cycles, getters that throw,
 * BigInts, functions and depth blowups all resolve to a placeholder instead of
 * throwing.
 */
export function jsonSafe(
  value: unknown,
  depth = 0,
  seen = new WeakSet<object>(),
  budget: { left: number } = { left: JSON_SAFE_MAX_NODES },
): JsonValue {
  try {
    if (budget.left <= 0) return '[…]';
    budget.left -= 1;
    if (value === null || value === undefined) return null;
    const type = typeof value;
    if (type === 'string') return (value as string).slice(0, MAX_STRING);
    if (type === 'number') return Number.isFinite(value as number) ? (value as number) : String(value);
    if (type === 'boolean') return value as boolean;
    if (type === 'bigint') return (value as bigint).toString();
    if (type === 'function' || type === 'symbol') return null;
    if (depth >= MAX_DEPTH) return '[…]';
    const object = value as object;
    if (seen.has(object)) return '[circular]';
    seen.add(object);
    try {
      if (Array.isArray(object)) {
        return object.slice(0, MAX_ARRAY).map((item) => jsonSafe(item, depth + 1, seen, budget));
      }
      let keys: string[];
      try {
        keys = Object.keys(object);
      } catch {
        return '[unreadable]';
      }
      const out: { [key: string]: JsonValue } = {};
      for (const key of keys.slice(0, MAX_KEYS)) {
        try {
          out[key] = jsonSafe((object as Record<string, unknown>)[key], depth + 1, seen, budget);
        } catch {
          out[key] = '[unreadable]';
        }
      }
      return out;
    } finally {
      // Cycle detection is path-based: a shared (non-cyclic) reference that
      // appears twice must render twice, not as a false `[circular]`.
      seen.delete(object);
    }
  } catch {
    try {
      return String(value).slice(0, 200);
    } catch {
      return '[unreadable]';
    }
  }
}

/** Session events are delivered wrapped as `{ name, payload, ...fields }`;
 *  unwrap while keeping the top-level fields (session_id, timestamp). */
function unwrapPayload(payload: unknown): Record<string, unknown> {
  if (!isRecord(payload)) return {};
  const inner = isRecord(payload.payload) ? payload.payload : undefined;
  if (!inner) return payload;
  const outer: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(payload)) {
    if (key === 'payload') continue;
    outer[key] = value;
  }
  return { ...inner, ...outer };
}

/** An embedded `EventEnvelope` arrives as the payload of a Tauri event. */
function embeddedEnvelope(payload: Record<string, unknown>): Record<string, unknown> | undefined {
  return typeof payload.kind === 'string' && (isRecord(payload.scope) || 'event_id' in payload)
    ? payload
    : undefined;
}

function humanize(value: string): string {
  return value.replace(/[._-]+/g, ' ').trim();
}

function shortId(value: string | undefined): string | undefined {
  if (!value) return undefined;
  return value.length > 14 ? value.slice(0, 12) : value;
}

function shortHash(value: string | undefined): string | undefined {
  if (!value) return undefined;
  return value.length > 12 ? value.slice(0, 10) : value;
}

function clampText(value: string, max = 160): string {
  const text = value.replace(/\s+/g, ' ').trim();
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}

function actionOf(kind: string): string {
  const parts = kind.split('.');
  return parts[parts.length - 1] ?? kind;
}

function severityForRunStatus(status: string): RuntimeSeverity {
  switch (status) {
    case 'completed':
      return 'success';
    case 'failed':
    case 'exhausted':
      return 'error';
    case 'aborted':
    case 'suspended':
    case 'recovering':
    case 'verifying':
    case 'cancelling':
      return 'warning';
    default:
      return 'info';
  }
}

const RECOVERY_KIND_LABELS: Readonly<Record<string, string>> = {
  provider: 'retrying the model request',
  waiting: 'waiting for the model',
  streaming: 'receiving the model response',
  stall: 'provider stalled; retrying',
  context: 'reducing context',
  truncated: 'continuing a truncated turn',
  empty_turn: 'continuing after an empty turn',
  goal: 're-checking the goal',
  checking: 'checking changes',
  repair: 'repairing failed checks',
  loop: 'breaking a loop',
  resumed: 'resumed after interruption',
};

function readRecovery(payload: Record<string, unknown>, phase: 'detected' | 'resumed' | 'reconciled' | 'abandoned' | 'failed') {
  const kind = readString(payload.kind, payload.reason, payload.phase);
  const outcome = readString(payload.outcome, payload.result);
  const operation = readString(payload.operation, payload.operation_id, payload.intent);
  return {
    phase,
    kind,
    attempt: readNumber(payload.attempt),
    maxAttempts: readNumber(payload.max_attempts, payload.maxAttempts),
    operation,
    outcome,
    detail: readString(payload.detail, payload.message, payload.error),
  };
}

function readInstruction(
  payload: Record<string, unknown>,
  delta: Record<string, unknown> | undefined,
): { revision?: string; totalHash?: string; changed: { source: string; hash: string }[]; removed: string[] } {
  const changed: { source: string; hash: string }[] = [];
  const removed: string[] = [];
  const source = delta ?? readRecord(payload.delta);
  if (source) {
    for (const [name, hash] of Object.entries(source)) {
      if (typeof hash !== 'string') continue;
      if (hash === 'removed') {
        if (removed.length < 24) removed.push(name);
      } else if (changed.length < 24) changed.push({ source: name, hash });
    }
  }
  return {
    revision: readId(payload.revision, payload.snapshot_revision),
    totalHash: readId(payload.total_hash, payload.totalHash),
    changed,
    removed,
  };
}

function instructionSummary(instruction: { revision?: string; totalHash?: string; changed: { source: string; hash: string }[]; removed: string[] }): string {
  const count = instruction.changed.length + instruction.removed.length;
  const bits = [`Instructions updated`, `${count} source${count === 1 ? '' : 's'}`];
  if (instruction.revision) bits.push(`rev ${instruction.revision}`);
  const hash = shortHash(instruction.totalHash ?? instruction.changed[0]?.hash);
  if (hash) bits.push(hash);
  return bits.join(' · ');
}

function readQuality(payload: Record<string, unknown>): QualityGateSummary | undefined {
  const findings = payload.findings;
  const findingList = Array.isArray(findings) ? findings : undefined;
  const passed = readBoolean(payload.passed);
  if (findingList === undefined && passed === undefined && typeof findings !== 'number') {
    return undefined;
  }
  let strict = readNumber(payload.strict) ?? 0;
  let advisory = readNumber(payload.advisory) ?? 0;
  const baselined = readNumber(payload.baselined) ?? 0;
  let listed = 0;
  if (findingList) {
    listed = findingList.length;
    strict = 0;
    advisory = 0;
    for (const finding of findingList) {
      const row = readRecord(finding);
      const severity = readString(row?.severity, row?.level);
      if (severity === 'error' || severity === 'strict') strict += 1;
      else advisory += 1;
    }
  }
  const count = readNumber(findings) ?? listed;
  const affected = payload.affected_tests;
  const summary: QualityGateSummary = {
    gate: readString(payload.gate, payload.check, payload.level) ?? 'quality',
    passed: passed ?? (count === 0),
    findings: count,
    newFindings: readNumber(payload.new_findings) ?? count - baselined,
    baselined,
    strict,
    advisory,
    affectedTests: readNumber(payload.affected_tests) ?? (Array.isArray(affected) ? affected.length : 0),
    durationMs: readNumber(payload.duration_ms, payload.durationMs) ?? 0,
    truncated: readBoolean(payload.truncated) ?? false,
    level: readString(payload.level),
  };
  return summary;
}

interface Described {
  label: string;
  summary: string;
  severity: RuntimeSeverity;
  status: string;
  quality?: QualityGateSummary;
  instruction?: { revision?: string; totalHash?: string; changed: { source: string; hash: string }[]; removed: string[] };
  recovery?: ReturnType<typeof readRecovery>;
}

function describe(kind: string, namespace: string, payload: Record<string, unknown>): Described {
  const action = actionOf(kind);
  const toolName = readString(payload.name, payload.tool, payload.tool_name);

  switch (namespace) {
    case 'ark': {
      if (kind.startsWith('ark.run.')) {
        const status = readString(payload.status) ?? action;
        const reason = readString(payload.reason);
        const previous = readString(payload.previous);
        const transition = previous && previous !== status ? ` · ${previous} → ${status}` : '';
        return {
          label: 'Run',
          summary: clampText(`Run ${status}${transition}${reason ? ` · ${reason}` : ''}`),
          severity: severityForRunStatus(status),
          status,
        };
      }
      if (kind.startsWith('ark.turn.')) {
        const status = readString(payload.status) ?? action;
        const turn = shortId(readString(payload.turn, payload.turn_id));
        return {
          label: 'Turn',
          summary: clampText(`Turn ${status}${turn ? ` · ${turn}` : ''}`),
          severity: severityForRunStatus(status),
          status,
        };
      }
      if (/recover/i.test(action)) {
        const recovery = readRecovery(payload, 'detected');
        return {
          label: 'Recovery',
          summary: clampText(`Recovery · ${recovery.kind ? RECOVERY_KIND_LABELS[recovery.kind] ?? humanize(recovery.kind) : 'run recovering'}`),
          severity: 'warning',
          status: 'recovering',
          recovery,
        };
      }
      return {
        label: 'Runtime event',
        summary: clampText(`Unrecognised runtime event · ${kind}`),
        severity: 'info',
        status: 'unknown',
      };
    }
    case 'core': {
      const session = shortId(readString(payload.session, payload.session_id));
      const what = kind.startsWith('core.runtime.')
        ? `Runtime ${action}`
        : `Session ${action}${session ? ` · ${session}` : ''}`;
      return {
        label: kind.startsWith('core.runtime.') ? 'Runtime' : 'Session',
        summary: clampText(what),
        severity: action === 'stopped' || action === 'closed' ? 'warning' : 'info',
        status: action,
      };
    }
    case 'skill': {
      const name = readString(payload.name, payload.skill, payload.skill_id);
      return {
        label: 'Skill',
        summary: clampText(`Skill ${action}${name ? ` · ${name}` : ''}`),
        severity: action === 'activated' ? 'success' : 'info',
        status: action,
      };
    }
    case 'codemode': {
      const script = shortId(readString(payload.script, payload.script_id, payload.name));
      return {
        label: 'Code Mode',
        summary: clampText(`Code script ${action}${script ? ` · ${script}` : ''}`),
        severity: action === 'failed' ? 'error' : action === 'completed' ? 'success' : 'info',
        status: action,
      };
    }
    case 'tool': {
      if (kind === 'tool.permission.decided') {
        const decision = readString(payload.decision) ?? 'ask';
        return {
          label: 'Permission',
          summary: clampText(`Permission ${decision}${toolName ? ` · ${toolName}` : ''}`),
          severity: decision === 'deny' ? 'warning' : decision === 'allow' ? 'success' : 'info',
          status: decision,
        };
      }
      return {
        label: 'Tool',
        summary: clampText(`Tool ${toolName ?? 'call'} ${action}`),
        severity: action === 'failed' ? 'error' : action === 'completed' ? 'success' : 'info',
        status: action,
      };
    }
    case 'agent': {
      const id = shortId(readString(payload.agent, payload.agent_id, payload.sub_agent_id, payload.task_id));
      const goal = readString(payload.goal, payload.description);
      return {
        label: 'Agent',
        summary: clampText(`Agent ${action}${id ? ` · ${id}` : ''}${goal ? ` · ${clampText(goal, 60)}` : ''}`),
        severity: action === 'retired' && readString(payload.status) === 'failed' ? 'error' : action === 'spawned' ? 'info' : 'success',
        status: action,
      };
    }
    case 'mailbox': {
      const depth = readNumber(payload.depth);
      const mailbox = shortId(readString(payload.mailbox, payload.mailbox_id));
      return {
        label: 'Mailbox',
        summary: clampText(`Mailbox ${action}${mailbox ? ` · ${mailbox}` : ''}${depth !== undefined ? ` · depth ${depth}` : ''}`),
        severity: action === 'dead_lettered' ? 'warning' : 'info',
        status: action,
      };
    }
    case 'context': {
      if (kind === 'context.compiled') {
        const instruction = readInstruction(payload, undefined);
        return {
          label: 'Instructions',
          summary: clampText(instructionSummary(instruction)),
          severity: 'info',
          status: 'updated',
          instruction,
        };
      }
      if (kind === 'context.compacted') {
        const before = readNumber(payload.before_tokens);
        const after = readNumber(payload.after_tokens);
        const stage = readString(payload.stage);
        const running = action === 'started';
        return {
          label: 'Context',
          summary: clampText(
            `Context ${running ? 'compaction started' : 'compacted'}` +
              (before !== undefined && after !== undefined ? ` · ${before} → ${after} tokens` : stage ? ` · ${stage}` : ''),
          ),
          severity: 'info',
          status: running ? 'running' : 'completed',
        };
      }
      if (kind === 'context.snapshot') {
        const used = readNumber(payload.used_tokens, payload.input_tokens);
        const budget = readNumber(payload.budget_tokens, payload.input_budget);
        const instructions = readRecord(payload.instructions);
        const instruction = instructions
          ? {
              revision: readId(instructions.revision),
              totalHash: readId(instructions.total_hash),
              changed: Object.entries(readRecord(instructions.layers) ?? {})
                .slice(0, 24)
                .map(([source, hash]) => ({ source, hash: String(hash) })),
              removed: [],
            }
          : undefined;
        const bits = ['Context snapshot'];
        if (used !== undefined) bits.push(budget ? `${used}/${budget} tokens` : `${used} tokens`);
        if (instruction?.revision) bits.push(`rev ${instruction.revision}`);
        if (instruction?.totalHash) bits.push(shortHash(instruction.totalHash) ?? '');
        return {
          label: 'Context',
          summary: clampText(bits.filter(Boolean).join(' · ')),
          severity: 'info',
          status: 'recorded',
          instruction,
        };
      }
      if (kind === 'context.truncated') {
        const dropped = readNumber(payload.dropped_tokens, payload.dropped);
        return {
          label: 'Context',
          summary: clampText(`Context truncated${dropped !== undefined ? ` · ${dropped} tokens dropped` : ''}`),
          severity: 'warning',
          status: 'truncated',
        };
      }
      return { label: 'Context', summary: clampText(`Context ${humanize(action)}`), severity: 'info', status: action };
    }
    case 'vanta': {
      const outcome = readString(payload.outcome);
      const detail = readString(payload.summary, payload.detail);
      return {
        label: 'Vanta',
        summary: clampText(
          `Vanta ${kind.endsWith('retrieved') ? 'retrieved context' : 'memory updated'}` +
            (outcome ? ` · ${outcome}` : '') +
            (detail ? ` · ${clampText(detail, 60)}` : ''),
        ),
        severity: outcome === 'failed' ? 'warning' : 'info',
        status: outcome ?? action,
      };
    }
    case 'memory': {
      const scope = readString(payload.scope);
      const memoryKind = readString(payload.kind, payload.memory_kind);
      const detail = readString(payload.summary, payload.detail);
      return {
        label: 'Memory',
        summary: clampText(
          `Memory ${action}` +
            (scope ? ` · ${scope}` : '') +
            (memoryKind ? ` · ${memoryKind}` : '') +
            (detail ? ` · ${clampText(detail, 60)}` : ''),
        ),
        severity: action === 'retracted' ? 'warning' : 'info',
        status: action,
      };
    }
    case 'quality': {
      if (kind === 'quality.gate.started') {
        const scope = readRecord(payload.scope);
        const scopeLabel =
          scope?.type === 'project'
            ? 'whole project'
            : scope?.type === 'explicit' && Array.isArray(scope.paths)
              ? `${scope.paths.length} path${scope.paths.length === 1 ? '' : 's'}`
              : scope?.type === 'changed_files'
                ? 'changed files'
                : undefined;
        const level = readString(payload.level);
        return {
          label: 'Quality gate',
          summary: clampText(`Quality gate started${scopeLabel ? ` · ${scopeLabel}` : ''}${level ? ` · ${level}` : ''}`),
          severity: 'info',
          status: 'running',
        };
      }
      if (kind === 'quality.gate.completed') {
        const quality = readQuality(payload);
        if (!quality) {
          return { label: 'Quality gate', summary: 'Quality gate completed', severity: 'info', status: 'completed' };
        }
        return {
          label: 'Quality gate',
          summary: clampText(
            `Quality gate ${quality.passed ? 'passed' : 'failed'} · ${quality.findings} finding${
              quality.findings === 1 ? '' : 's'
            } · ${quality.durationMs} ms`,
          ),
          severity: quality.passed ? 'success' : 'error',
          status: quality.passed ? 'passed' : 'failed',
          quality,
        };
      }
      if (kind === 'quality.finding.reported') {
        const severity = readString(payload.severity, payload.level);
        const rule = readString(payload.rule) ?? 'finding';
        const message = readString(payload.message) ?? '';
        const file = readString(payload.file);
        const line = readNumber(payload.line);
        const where = file ? ` · ${file}${line ? `:${line}` : ''}` : '';
        return {
          label: 'Quality finding',
          summary: clampText(`${rule}${message ? ` · ${message}` : ''}${where}`),
          severity: severity === 'error' || severity === 'strict' ? 'error' : 'warning',
          status: severity ?? 'reported',
        };
      }
      return { label: 'Quality', summary: clampText(`Quality ${humanize(action)}`), severity: 'info', status: action };
    }
    case 'checkpoint': {
      const label = readString(payload.label);
      const checkpoint = shortId(readString(payload.checkpoint, payload.checkpoint_id, payload.id));
      return {
        label: 'Checkpoint',
        summary: clampText(`Checkpoint ${action}${label ? ` · ${label}` : checkpoint ? ` · ${checkpoint}` : ''}`),
        severity: action === 'restored' ? 'success' : 'info',
        status: action,
      };
    }
    case 'gateway': {
      const attempt = readNumber(payload.attempt);
      const max = readNumber(payload.max_attempts);
      const model = readString(payload.model);
      const bits = [`Model request ${humanize(action)}`];
      if (attempt !== undefined) bits.push(`attempt ${attempt}${max ? `/${max}` : ''}`);
      if (model) bits.push(model);
      return {
        label: 'Gateway',
        summary: clampText(bits.join(' · ')),
        severity: action === 'failed' ? 'error' : action === 'retried' ? 'warning' : action === 'completed' ? 'success' : 'info',
        status: action,
      };
    }
    case 'recovery': {
      const phase =
        action === 'resumed'
          ? 'resumed'
          : action === 'abandoned'
            ? 'abandoned'
            : action === 'failed'
              ? 'failed'
              : action === 'reconciled'
                ? 'reconciled'
                : 'detected';
      const recovery = readRecovery(payload, phase);
      const detail = recovery.kind ? RECOVERY_KIND_LABELS[recovery.kind] ?? humanize(recovery.kind) : '';
      const summary =
        phase === 'resumed'
          ? 'Resumed after interruption'
          : phase === 'reconciled'
            ? `Operation reconciled${recovery.outcome ? ` · ${recovery.outcome}` : ''}`
            : phase === 'abandoned'
              ? 'Recovery abandoned'
              : phase === 'failed'
                ? 'Recovery failed'
                : `Interrupted${detail ? ` · ${detail}` : ''}`;
      return {
        label: 'Recovery',
        summary: clampText(
          summary +
            (recovery.attempt !== undefined ? ` · attempt ${recovery.attempt}${recovery.maxAttempts ? `/${recovery.maxAttempts}` : ''}` : ''),
        ),
        severity: phase === 'failed' || phase === 'abandoned' ? 'error' : phase === 'resumed' || phase === 'reconciled' ? 'success' : 'warning',
        status: phase,
        recovery,
      };
    }
    default: {
      return {
        label: 'Runtime event',
        summary: clampText(`Unrecognised runtime event · ${kind}`),
        severity: 'info',
        status: 'unknown',
      };
    }
  }
}

/** Parse one runtime event. Returns `null` for non-runtime kinds and for
 *  input that is not an event at all; never throws on a malformed payload. */
export function parseRuntimeEvent(input: RuntimeEventInput): RuntimeEventView | null {
  try {
    const rawKind = readString(input.kind);
    if (!rawKind) return null;

    const rawPayload = isRecord(input.payload) ? input.payload : undefined;
    // A full EventEnvelope can arrive as the Tauri payload itself. Detect it
    // before unwrapping: unwrapPayload merges the envelope's inner payload into
    // the outer fields, which would make the envelope indistinguishable after.
    const embedded = rawPayload ? embeddedEnvelope(rawPayload) : undefined;
    let payload: Record<string, unknown>;
    let envelopeScope: Record<string, unknown> | undefined;
    let envelopeSeq: number | undefined;
    let envelopeTs: number | undefined;
    let envelopeId: string | undefined;
    let kind = rawKind;
    if (embedded) {
      envelopeScope = readRecord(embedded.scope);
      envelopeSeq = readNumber(embedded.seq);
      envelopeTs = readNumber(embedded.ts_ms);
      envelopeId = readString(embedded.event_id);
      kind = readString(embedded.kind) ?? rawKind;
      payload = readRecord(embedded.payload) ?? {};
    } else {
      payload = unwrapPayload(input.payload);
    }

    const normalized = normalizeRuntimeKind(kind);
    const namespace = runtimeNamespaceOf(normalized);
    if (!NAMESPACE_SET.has(namespace)) return null;

    const scopeRecord = envelopeScope ?? readRecord(payload.scope);
    const seq = readNumber(input.seq, envelopeSeq, payload.__haru_seq, payload.seq);
    const ts = readNumber(input.tsMs, envelopeTs, payload.__haru_ts, payload.ts_ms, payload.timestamp, payload.ts) ?? 0;
    const eventId = readString(input.eventId, envelopeId, payload.event_id);
    const session = readString(scopeRecord?.session, payload.session_id, payload.sessionId);
    const project = readString(scopeRecord?.project, payload.project_dir, payload.projectDir, payload.project, input.project);
    const thread = readString(scopeRecord?.thread, payload.thread_id, payload.threadId, input.thread);
    const run = readString(scopeRecord?.run, payload.run, payload.run_id);
    const agent = readString(scopeRecord?.agent, payload.agent, payload.agent_id, payload.sub_agent_id);

    const descriptor = describe(normalized, namespace, payload);
    const dedupeKeys: string[] = [];
    if (eventId) dedupeKeys.push(`id:${eventId}`);
    if (seq !== undefined) dedupeKeys.push(`seq:${seq}`);
    const id = eventId ?? (seq !== undefined ? `seq:${seq}` : `local:${normalized}:${ts}`);

    return {
      id,
      dedupeKeys,
      seq: seq ?? null,
      ts,
      namespace,
      kind: normalized,
      rawKind: normalized === rawKind ? undefined : rawKind,
      family: runtimeFamilyOf(namespace),
      label: descriptor.label,
      summary: descriptor.summary,
      severity: descriptor.severity,
      status: descriptor.status,
      scope: { project: project ?? '', thread: thread ?? '', session, run, agent },
      payload: jsonSafe(payload),
      quality: descriptor.quality,
      instruction: descriptor.instruction,
      recovery: descriptor.recovery,
      source: embedded ? 'ark-envelope' : 'tauri',
    };
  } catch {
    return null;
  }
}

/**
 * Parse either wire shape: an ARK `EventEnvelope`, the daemon's `BusEvent`
 * (`{ event, payload, seq, ts_ms }`), or an already-flattened event object.
 */
export function parseRuntimeEnvelope(raw: unknown): RuntimeEventView | null {
  try {
    if (!isRecord(raw)) return null;
    // EventEnvelope
    if (typeof raw.kind === 'string' && (isRecord(raw.scope) || 'event_id' in raw || 'payload' in raw)) {
      return parseRuntimeEvent({
        kind: raw.kind,
        payload: raw,
        seq: readNumber(raw.seq),
        tsMs: readNumber(raw.ts_ms),
        eventId: readString(raw.event_id),
        project: readString(readRecord(raw.scope)?.project),
        thread: readString(readRecord(raw.scope)?.thread),
      });
    }
    // BusEvent
    if (typeof raw.event === 'string') {
      return parseRuntimeEvent({
        kind: raw.event,
        payload: raw.payload,
        seq: readNumber(raw.seq),
        tsMs: readNumber(raw.ts_ms),
      });
    }
    // Flattened payload with a `kind` or a `type` but no event name.
    if (typeof raw.type === 'string') {
      return parseRuntimeEvent({ kind: raw.type, payload: raw });
    }
    return null;
  } catch {
    return null;
  }
}
