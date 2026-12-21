/**
 * Attention classifier for runtime events.
 *
 * The runtime timeline is a developer surface that sits inline in the chat, so
 * only errors are primary: they keep their line, print the readable reason and
 * stay expanded. Memory writes, run lifecycle, recoveries, warnings and every
 * other internal event fold behind one `Details · N` row, and the timeline
 * renders nothing at all when there is no error to show.
 *
 * Errors are never internal: they are detected from the payload's severity,
 * status and kind, so an unrecognised event that failed still surfaces.
 * Anything unrecognised and not an error defaults to `internal`.
 */

import type {
  JsonValue,
  RuntimeEventGroup,
  RuntimeEventView,
  RuntimeSeverity,
} from '../events/types';

export type RuntimeAttention = 'primary' | 'internal';

export interface RuntimeAttentionView {
  attention: RuntimeAttention;
  /** Three or four word label ("Run failed", "Memory updated"). */
  label: string;
  /** One readable detail line; the reason for errors. */
  detail: string;
  error: boolean;
  warning: boolean;
}

/** Kinds that are a warning needing the person's attention. */
const ACTION_KINDS = new Set(['quality.finding.reported', 'mailbox.dead_lettered']);

const ERROR_STATUSES = new Set(['failed', 'error', 'abandoned', 'exhausted']);

/** `true` when the event is a failure, from severity, status or kind. */
export function isRuntimeError(event: RuntimeEventView): boolean {
  if (event.severity === 'error') return true;
  if (ERROR_STATUSES.has(event.status)) return true;
  const failing = /(?:^|[._-])(failed|error|abandoned|exhausted)$/;
  return failing.test(event.kind) || (event.rawKind !== undefined && failing.test(event.rawKind));
}

function payloadOf(event: RuntimeEventView): Record<string, JsonValue> | undefined {
  const payload = event.payload;
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return undefined;
  return payload as Record<string, JsonValue>;
}

function textOf(value: JsonValue | undefined): string | undefined {
  if (typeof value === 'string' && value.trim()) return value.trim();
  if (typeof value === 'number' && Number.isFinite(value)) return String(value);
  return undefined;
}

/** One bounded line: whitespace collapsed, long text ellipsized. */
export function clampRuntimeText(text: string, max = 160): string {
  const clean = text.replace(/\s+/g, ' ').trim();
  if (!clean) return '';
  return clean.length > max ? `${clean.slice(0, max - 1)}…` : clean;
}

/** The readable one-line reason of a failure, from the payload or summary. */
export function runtimeErrorReason(event: RuntimeEventView): string {
  const payload = payloadOf(event);
  const nested = payload?.error;
  const nestedRecord =
    nested && typeof nested === 'object' && !Array.isArray(nested)
      ? (nested as Record<string, JsonValue>)
      : undefined;
  const reason =
    textOf(payload?.reason) ??
    textOf(payload?.message) ??
    textOf(payload?.detail) ??
    textOf(nestedRecord?.message) ??
    textOf(payload?.error) ??
    (event.recovery?.detail ? clampRuntimeText(event.recovery.detail) : undefined) ??
    (event.recovery?.outcome ? clampRuntimeText(event.recovery.outcome) : undefined);
  if (reason) return clampRuntimeText(reason);
  return clampRuntimeText(event.summary || event.label) || 'Runtime error';
}

function needsAction(event: RuntimeEventView): boolean {
  if (event.kind === 'tool.permission.decided') return event.status !== 'allow';
  return ACTION_KINDS.has(event.kind);
}

const PRIMARY_LABELS: Readonly<Record<string, string>> = {
  'memory.stored': 'Memory updated',
  'vanta.memory.updated': 'Memory updated',
  'memory.retracted': 'Memory retracted',
  'recovery.resumed': 'Recovered',
  'recovery.operation.reconciled': 'Recovered',
  'recovery.failed': 'Recovery failed',
  'recovery.abandoned': 'Recovery failed',
  'quality.finding.reported': 'Quality finding',
  'mailbox.dead_lettered': 'Message lost',
  'ark.run.started': 'Run started',
  'ark.run.completed': 'Run finished',
  'ark.run.failed': 'Run failed',
  'ark.run.exhausted': 'Run failed',
  'ark.run.aborted': 'Run stopped',
  'gateway.request.failed': 'Model request failed',
};

/** Three or four word label for the event. */
export function runtimeAttentionLabel(event: RuntimeEventView): string {
  if (event.kind === 'quality.gate.completed') {
    const failed = event.quality ? !event.quality.passed : event.status === 'failed';
    return failed ? 'Quality gate failed' : 'Quality gate passed';
  }
  if (event.kind === 'tool.permission.decided') {
    return event.status === 'deny' ? 'Permission denied' : 'Permission needed';
  }
  const known = PRIMARY_LABELS[event.kind];
  if (known) return known;
  if (isRuntimeError(event)) return `${event.label} failed`;
  return event.label;
}

/**
 * Classify one event as `primary` (kept by default) or `internal` (folded).
 * Errors are the only primary events: everything else is one row behind
 * `Details · N`.
 */
export function classifyRuntimeEvent(event: RuntimeEventView): RuntimeAttentionView {
  const error = isRuntimeError(event);
  return {
    attention: error ? 'primary' : 'internal',
    label: runtimeAttentionLabel(event),
    detail: error ? runtimeErrorReason(event) : '',
    error,
    warning: !error && needsAction(event),
  };
}

/** Classify a folded group; a group that carries any error stays primary. */
export function classifyRuntimeGroup(group: RuntimeEventGroup): RuntimeAttentionView {
  const event = group.events[group.events.length - 1];
  if (!event) {
    return { attention: 'internal', label: group.label, detail: '', error: false, warning: false };
  }
  const view = classifyRuntimeEvent(event);
  if (view.error || group.severity !== 'error') return view;
  // The group's worst event was an error even though its last one was not:
  // surface it with the failing event's own label and reason.
  const failed =
    [...group.events].reverse().find((candidate) => isRuntimeError(candidate)) ?? event;
  return {
    attention: 'primary',
    label: runtimeAttentionLabel(failed),
    detail: runtimeErrorReason(failed),
    error: true,
    warning: false,
  };
}

export interface RuntimePrimaryRow {
  kind: 'primary';
  key: string;
  label: string;
  detail: string;
  error: boolean;
  warning: boolean;
  severity: RuntimeSeverity;
  /** Events folded into this group. */
  count: number;
  groups: RuntimeEventGroup[];
}

export interface RuntimeDetailsRow {
  kind: 'details';
  key: 'runtime-details';
  /** Internal events hidden behind the toggle. */
  count: number;
  groups: RuntimeEventGroup[];
}

export type RuntimeTimelineRow = RuntimePrimaryRow | RuntimeDetailsRow;

/**
 * Rows for the default timeline: error lines in order, then every internal
 * group behind a single `Details · N` row. Nothing else is primary, so a host
 * can render nothing when this returns only a details row.
 */
export function buildRuntimeRows(groups: readonly RuntimeEventGroup[]): RuntimeTimelineRow[] {
  const rows: RuntimeTimelineRow[] = [];
  const internal: RuntimeEventGroup[] = [];
  let internalCount = 0;

  for (const group of groups) {
    const view = classifyRuntimeGroup(group);
    if (view.attention === 'internal') {
      internal.push(group);
      internalCount += group.count;
      continue;
    }
    rows.push({
      kind: 'primary',
      key: `primary:${group.key}`,
      label: view.label,
      detail: view.detail,
      error: view.error,
      warning: view.warning,
      severity: view.error ? 'error' : group.severity,
      count: group.count,
      groups: [group],
    });
  }

  if (internal.length > 0) {
    rows.push({ kind: 'details', key: 'runtime-details', count: internalCount, groups: internal });
  }
  return rows;
}
