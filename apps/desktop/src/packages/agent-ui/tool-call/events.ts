/**
 * Typed normalisation of tool / execution stream events.
 *
 * The harness emits many spellings for the same lifecycle moment (`done`,
 * `completed`, `success`, `stopped`, `aborted`, ...). Rendering code must not
 * guess: this module folds every spelling into one of six states and keeps the
 * two rules that matter for honest UI:
 *
 *  - a stop / abort / cancellation is `cancelled`, never `failed`;
 *  - a denied approval is `denied`, never `failed`.
 *
 * `failed` is reserved for a run that actually errored.
 */

export type ExecutionStatus =
  | 'pending'
  | 'running'
  | 'completed'
  | 'failed'
  | 'denied'
  | 'cancelled';

const STATUS_MAP: Record<string, ExecutionStatus> = {
  // pending
  pending: 'pending',
  queued: 'pending',
  waiting: 'pending',
  scheduled: 'pending',
  created: 'pending',
  requested: 'pending',
  // running
  running: 'running',
  active: 'running',
  started: 'running',
  streaming: 'running',
  in_progress: 'running',
  'in-progress': 'running',
  working: 'running',
  // completed
  completed: 'completed',
  complete: 'completed',
  done: 'completed',
  success: 'completed',
  succeeded: 'completed',
  finished: 'completed',
  ok: 'completed',
  // failed
  failed: 'failed',
  failure: 'failed',
  error: 'failed',
  errored: 'failed',
  crashed: 'failed',
  // denied
  denied: 'denied',
  rejected: 'denied',
  declined: 'denied',
  blocked: 'denied',
  // cancelled
  cancelled: 'cancelled',
  canceled: 'cancelled',
  aborted: 'cancelled',
  stopped: 'cancelled',
  stop: 'cancelled',
  interrupted: 'cancelled',
  killed: 'cancelled',
  timeout: 'cancelled',
  timed_out: 'cancelled',
};

/** Fold any backend spelling into one lifecycle state. Unknown -> pending. */
export function normalizeExecutionStatus(raw: unknown): ExecutionStatus {
  // Event payloads cross a JSON boundary: a number or object here is a
  // malformed event, not a reason to throw inside a render.
  if (typeof raw !== 'string' || !raw.trim()) return 'pending';
  return STATUS_MAP[raw.trim().toLowerCase()] ?? 'pending';
}

/** A state that will not change again without a new event. */
export function isTerminalStatus(status: ExecutionStatus): boolean {
  return status === 'completed' || status === 'failed' || status === 'denied' || status === 'cancelled';
}

/**
 * Only a real error counts as failure. A stopped run and a denied approval are
 * terminal but deliberately not failures, so a Stop button never paints red.
 */
export function isFailureStatus(status: ExecutionStatus): boolean {
  return status === 'failed';
}

export interface RawExecutionEvent {
  id?: string;
  tool?: string;
  status?: string;
  error?: string;
  output?: string;
  reasoning?: string;
  [key: string]: unknown;
}

export interface NormalizedExecutionEvent {
  id: string;
  tool: string;
  status: ExecutionStatus;
  terminal: boolean;
  failed: boolean;
  error?: string;
  output?: string;
  /** Present only when the source event actually carried reasoning text. */
  reasoning?: string;
}

/**
 * Normalise one raw event. Optional fields are attached only when the source
 * provided them, so `reasoning` (and `output`) can never be rendered as an
 * empty box the model did not send.
 */
export function normalizeExecutionEvent(
  raw: RawExecutionEvent | null | undefined,
): NormalizedExecutionEvent {
  const source: RawExecutionEvent = raw ?? {};
  const status = normalizeExecutionStatus(source.status);
  const event: NormalizedExecutionEvent = {
    id: typeof source.id === 'string' ? source.id : '',
    tool: typeof source.tool === 'string' ? source.tool : '',
    status,
    terminal: isTerminalStatus(status),
    failed: isFailureStatus(status),
  };
  if (typeof source.error === 'string' && source.error.length > 0) event.error = source.error;
  if (typeof source.output === 'string' && source.output.length > 0) event.output = source.output;
  if (typeof source.reasoning === 'string' && source.reasoning.length > 0) event.reasoning = source.reasoning;
  return event;
}
