/**
 * Typed view model for ARK/Core runtime events.
 *
 * The wire contract is `haru-protocol` (`EventEnvelope`): `event_id`, `seq`,
 * `ts_ms`, `scope`, `kind`, `payload`. Today the desktop emits the payload half
 * of that contract on the existing bus names (`quality.check.completed`,
 * `session.run.recovery`, ...); this model normalises both shapes into one
 * render type and never throws on a malformed payload.
 */

/** Chip bucket used by the timeline filter bar. */
export type RuntimeFamily =
  | 'ark'
  | 'quality'
  | 'memory'
  | 'skills'
  | 'recovery'
  | 'tools'
  | 'other';

/** Visual tone of a row. Never a claim the payload does not support. */
export type RuntimeSeverity = 'info' | 'success' | 'warning' | 'error';

/** JSON-safe detail tree (bounded by the parser). */
export type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | { [key: string]: JsonValue };

/** Where a runtime event happened, flattened from `EventScope` + payload. */
export interface RuntimeEventScope {
  project: string;
  thread: string;
  session?: string;
  run?: string;
  agent?: string;
}

/** One Quality Gate pass, read from the real `quality.check.completed`
 *  payload (counts) or the ARK `QualityGatePayload` (finding list). */
export interface QualityGateSummary {
  gate: string;
  passed: boolean;
  findings: number;
  newFindings: number;
  baselined: number;
  strict: number;
  advisory: number;
  affectedTests: number;
  durationMs: number;
  truncated: boolean;
  level?: string;
}

/** Instruction revision update (`session.instructions.updated` delta, or the
 *  `instructions` block of a context snapshot). */
export interface InstructionRevisionSummary {
  revision?: string;
  totalHash?: string;
  changed: { source: string; hash: string }[];
  removed: string[];
}

/** Recovery activity: a detected interruption, a resume, or a reconciled
 *  operation. */
export interface RecoverySummary {
  phase: 'detected' | 'resumed' | 'reconciled' | 'abandoned' | 'failed';
  kind?: string;
  attempt?: number;
  maxAttempts?: number;
  operation?: string;
  outcome?: string;
  detail?: string;
}

/** One runtime event, ready to render. */
export interface RuntimeEventView {
  /** Stable row id (envelope event_id, else the bus sequence, else local). */
  id: string;
  /** Keys this event is deduplicated by (event id and/or sequence). */
  dedupeKeys: string[];
  seq: number | null;
  /** Unix milliseconds. `0` means the source carried no timestamp. */
  ts: number;
  /** First dotted segment of the normalised kind (`ark`, `quality`, ...). */
  namespace: string;
  /** Normalised ARK kind (`quality.gate.completed`). */
  kind: string;
  /** The bus name this came from when it was normalised. */
  rawKind?: string;
  family: RuntimeFamily;
  /** Short kind label ("Quality gate"). */
  label: string;
  /** One-line human summary. */
  summary: string;
  severity: RuntimeSeverity;
  /** Short lowercase state ("running", "passed", "interrupted"). */
  status: string;
  scope: RuntimeEventScope;
  /** Bounded, JSON-safe detail. */
  payload: JsonValue;
  quality?: QualityGateSummary;
  instruction?: InstructionRevisionSummary;
  recovery?: RecoverySummary;
  /** `ark-envelope` when the source was a typed `EventEnvelope`, else
   *  `tauri` for an existing bus payload. */
  source: 'ark-envelope' | 'tauri';
}

/** Input accepted by {@link parseRuntimeEvent}. */
export interface RuntimeEventInput {
  /** Bus name or ARK kind. */
  kind: string;
  payload?: unknown;
  seq?: number;
  tsMs?: number;
  eventId?: string;
  project?: string;
  thread?: string;
}

/** Consecutive events of the same kind, folded into one collapsible row. */
export interface RuntimeEventGroup {
  key: string;
  kind: string;
  family: RuntimeFamily;
  label: string;
  severity: RuntimeSeverity;
  status: string;
  count: number;
  firstTs: number;
  lastTs: number;
  events: RuntimeEventView[];
}

export type RuntimeFilter = 'all' | RuntimeFamily;

export interface RuntimeFilterChip {
  id: RuntimeFilter;
  label: string;
  count: number;
}
