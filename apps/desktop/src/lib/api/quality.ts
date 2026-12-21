import { invoke } from '../transport';

/** Enforcement level resolved by one quality run. */
export type QualityLevel = 'advisory' | 'strict' | 'adaptive';

/** What a run covers. Mirrors the Rust `QualityScope` enum's tagged shape. */
export type QualityScope =
  | { type: 'project' }
  | { type: 'changed_files' }
  | { type: 'explicit'; paths: string[] };

export type QualityCheckStatus =
  | 'ran'
  | 'skipped'
  | 'timed_out'
  | 'failed'
  | 'unavailable';

/** One observed violation. `baseline` findings are existing debt: never blocking. */
export interface QualityFinding {
  rule: string;
  level: QualityLevel;
  file?: string | null;
  line?: number | null;
  message: string;
  baseline: boolean;
}

/** One check that was considered, and what happened to it. */
export interface QualityCheck {
  name: string;
  status: QualityCheckStatus;
  detail?: string | null;
  duration_ms: number;
}

/** Typed answer of `quality_check`. Mirrors `quality::QualityReport`. */
export interface QualityReport {
  level: QualityLevel;
  checks: QualityCheck[];
  findings: QualityFinding[];
  affected_tests: string[];
  duration_ms: number;
  truncated: boolean;
}

/** Canonical bus names for the `quality.*` family (`backend/src/events.rs`). */
export const QUALITY_EVENTS = {
  STARTED: 'quality.check.started',
  COMPLETED: 'quality.check.completed',
  VIOLATION: 'quality.violation',
} as const;

/** `quality.check.started` payload (`backend/src/quality/events.rs`). */
export interface QualityCheckStartedEvent {
  type: 'quality_check_started';
  project_dir: string;
  baseline_dir: string;
  scope: QualityScope;
  level: QualityLevel;
  depth: number;
}

/** `quality.violation` payload: one actionable finding. */
export interface QualityViolationEvent extends QualityFinding {
  type: 'quality_violation';
  project_dir: string;
}

/** `quality.check.completed` payload: the run summary. */
export interface QualityCheckCompletedEvent {
  type: 'quality_check_completed';
  project_dir: string;
  level: QualityLevel;
  passed: boolean;
  findings: number;
  new_findings: number;
  baselined: number;
  strict: number;
  advisory: number;
  affected_tests: number;
  duration_ms: number;
  truncated: boolean;
}

/**
 * Run the gate over `projectDir`. Reads only; never writes the baseline.
 *
 * `baselineDir` is the owning project when `projectDir` is a worktree: the
 * scan runs in the checkout, the debt record is read from the project. It
 * defaults to `projectDir` on the backend when omitted.
 */
export async function qualityCheck(
  projectDir: string,
  scope: QualityScope = { type: 'changed_files' },
  baselineDir?: string,
): Promise<QualityReport> {
  return invoke<QualityReport>('quality_check', {
    projectDir,
    scope,
    baselineDir: baselineDir ?? null,
  });
}

/**
 * Record every current finding as the baseline (existing debt).
 *
 * This writes `.haru/quality-baseline.json`, so UI callers confirm first.
 */
export async function qualityBaselineUpdate(
  projectDir: string,
  scope: QualityScope = { type: 'changed_files' },
  baselineDir?: string,
): Promise<QualityReport> {
  return invoke<QualityReport>('quality_baseline_update', {
    projectDir,
    scope,
    baselineDir: baselineDir ?? null,
  });
}

/** Human-readable text for anything a command threw. */
export function qualityErrorMessage(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

/**
 * True when the failure is "this build has no quality command" rather than a
 * real check failure: older desktop builds, a remote daemon that did not
 * register it, or a denied capability. The panel degrades to a quiet notice.
 */
export function isQualityUnavailable(error: unknown): boolean {
  const text = qualityErrorMessage(error);
  return /(unknown command|no such command|command .*not found|not registered|not allowed|cannot invoke)/i.test(
    text,
  );
}

/**
 * Do two spellings name the same project? The bus is process-wide, so a
 * listener filters on this. Separators and a trailing slash are normalised;
 * a case-different match is accepted because the paths that reach here come
 * from one host filesystem and Windows is case-insensitive.
 */
export function sameProject(a: string | null | undefined, b: string | null | undefined): boolean {
  if (!a || !b) return false;
  const normalise = (path: string) => path.replace(/\\/g, '/').replace(/\/+$/, '');
  const left = normalise(a);
  const right = normalise(b);
  return left === right || left.toLowerCase() === right.toLowerCase();
}

/** Stable identity of a finding, for de-duplicating live events against a report. */
export function findingKey(finding: QualityFinding): string {
  return [
    finding.rule,
    finding.file ?? '',
    finding.line ?? 0,
    finding.baseline ? 'baseline' : 'new',
    finding.message,
  ].join('\u0000');
}
