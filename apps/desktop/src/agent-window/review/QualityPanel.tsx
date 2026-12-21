import { useCallback, useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Loader } from '../../packages/motion';
import {
  ArrowClockwiseIcon as RefreshIcon,
  ShieldCheckIcon,
  WarningIcon,
} from '@phosphor-icons/react';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import {
  findingKey,
  isQualityUnavailable,
  qualityBaselineUpdate,
  qualityCheck,
  qualityErrorMessage,
  sameProject,
  QUALITY_EVENTS,
  type QualityCheckCompletedEvent,
  type QualityCheckStartedEvent,
  type QualityFinding,
  type QualityReport,
  type QualityViolationEvent,
} from '../../lib/api/quality';

export interface QualityPanelProps {
  /** Checkout the gate runs over (project root or the thread's worktree). */
  projectDir: string;
  /**
   * Owning project whose baseline is read/recorded. Defaults to `projectDir`;
   * a thread passes its project root while `projectDir` is the worktree.
   */
  baselineDir?: string;
  /** Optional human label for the checkout. */
  scopeLabel?: string;
}

const FINDING_RENDER_CAP = 100;
const TEST_RENDER_CAP = 100;

/** Split findings into the three groups the panel renders. */
export function bucketFindings(findings: QualityFinding[]): {
  blockers: QualityFinding[];
  advisory: QualityFinding[];
  baselined: QualityFinding[];
} {
  const blockers: QualityFinding[] = [];
  const advisory: QualityFinding[] = [];
  const baselined: QualityFinding[] = [];
  for (const finding of findings) {
    if (finding.baseline) baselined.push(finding);
    else if (finding.level === 'strict') blockers.push(finding);
    else advisory.push(finding);
  }
  return { blockers, advisory, baselined };
}

/**
 * Merge the on-demand report with live event findings. The report is the
 * authority: a live finding it already contains is dropped.
 */
export function mergeFindings(
  report: QualityReport | null,
  live: QualityFinding[],
): QualityFinding[] {
  const out: QualityFinding[] = [];
  const seen = new Set<string>();
  for (const finding of [...(report?.findings ?? []), ...live]) {
    const key = findingKey(finding);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(finding);
  }
  return out;
}

type ScopeChoice = 'changed_files' | 'project';

function findingTone(finding: QualityFinding): string {
  if (finding.baseline) return 'baselined';
  return finding.level === 'strict' ? 'strict' : 'advisory';
}

function location(finding: QualityFinding): string {
  if (!finding.file) return 'project';
  return finding.line ? `${finding.file}:${finding.line}` : finding.file;
}

function FindingGroup({ title, findings }: { title: string; findings: QualityFinding[] }) {
  if (findings.length === 0) return null;
  const shown = findings.slice(0, FINDING_RENDER_CAP);
  return (
    <section className="haw-quality-group" aria-label={title}>
      <div className="haw-quality-group-head">
        <span>{title}</span>
        <span>{findings.length}</span>
      </div>
      {shown.map((finding, index) => (
        <div
          key={`${finding.rule}:${finding.file ?? ''}:${finding.line ?? 0}:${index}`}
          className={`haw-quality-finding ${findingTone(finding)}`}
        >
          <span className="haw-quality-rule" title={finding.rule}>
            {finding.rule}
          </span>
          <span className="haw-quality-loc" title={location(finding)}>
            {location(finding)}
          </span>
          <span className="haw-quality-message">{finding.message}</span>
        </div>
      ))}
      {findings.length > shown.length && (
        <div className="haw-review-muted">
          Showing {shown.length} of {findings.length}.
        </div>
      )}
    </section>
  );
}

export default function QualityPanel({
  projectDir,
  baselineDir,
  scopeLabel,
}: QualityPanelProps) {
  const [scope, setScope] = useState<ScopeChoice>('changed_files');
  const [report, setReport] = useState<QualityReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const [confirmBaseline, setConfirmBaseline] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [liveRunning, setLiveRunning] = useState(false);
  const [liveFindings, setLiveFindings] = useState<QualityFinding[]>([]);
  const [liveSummary, setLiveSummary] = useState<QualityCheckCompletedEvent | null>(null);

  const baseline = baselineDir || projectDir;

  // A report belongs to the checkout it was run against; switching threads or
  // worktrees must not leave the previous project's verdict on screen.
  useEffect(() => {
    setReport(null);
    setError(null);
    setUnavailable(false);
    setNote(null);
    setConfirmBaseline(false);
    setLiveRunning(false);
    setLiveFindings([]);
    setLiveSummary(null);
  }, [projectDir]);

  // Live updates ride the shared bus (harness bridge -> globalEventBus). The
  // payloads name their checkout, so a busy multi-project window only reacts to
  // its own runs. Unsubscribed on unmount and on checkout switch.
  useEffect(() => {
    const offStarted = globalEventBus.on<QualityCheckStartedEvent>(
      QUALITY_EVENTS.STARTED,
      (payload) => {
        if (!sameProject(payload?.project_dir, projectDir)) return;
        setLiveRunning(true);
        setLiveFindings([]);
        setLiveSummary(null);
      },
    );
    const offViolation = globalEventBus.on<QualityViolationEvent>(
      QUALITY_EVENTS.VIOLATION,
      (payload) => {
        if (!sameProject(payload?.project_dir, projectDir)) return;
        setLiveFindings((current) =>
          current.some((finding) => findingKey(finding) === findingKey(payload))
            ? current
            : [...current, payload],
        );
      },
    );
    const offCompleted = globalEventBus.on<QualityCheckCompletedEvent>(
      QUALITY_EVENTS.COMPLETED,
      (payload) => {
        if (!sameProject(payload?.project_dir, projectDir)) return;
        setLiveRunning(false);
        setLiveSummary(payload);
      },
    );
    return () => {
      offStarted();
      offViolation();
      offCompleted();
    };
  }, [projectDir]);

  const merged = useMemo(() => mergeFindings(report, liveFindings), [report, liveFindings]);
  const buckets = useMemo(() => bucketFindings(merged), [merged]);

  const run = useCallback(async () => {
    if (!projectDir) return;
    setLoading(true);
    setError(null);
    setUnavailable(false);
    setNote(null);
    try {
      const next = await qualityCheck(projectDir, { type: scope }, baseline);
      setReport(next);
      // Reconcile: the report already lists what the live stream announced.
      setLiveFindings((current) =>
        current.filter(
          (finding) => !next.findings.some((known) => findingKey(known) === findingKey(finding)),
        ),
      );
      setLiveRunning(false);
      setLiveSummary(null);
    } catch (e) {
      if (isQualityUnavailable(e)) {
        setUnavailable(true);
      } else {
        setError(qualityErrorMessage(e));
      }
    } finally {
      setLoading(false);
    }
  }, [baseline, projectDir, scope]);

  const updateBaseline = useCallback(async () => {
    if (!projectDir) return;
    setUpdating(true);
    setError(null);
    setNote(null);
    try {
      const next = await qualityBaselineUpdate(projectDir, { type: scope }, baseline);
      setReport(next);
      setConfirmBaseline(false);
      setNote('Baseline recorded: existing debt no longer blocks, new violations still do.');
    } catch (e) {
      setConfirmBaseline(false);
      setError(qualityErrorMessage(e));
    } finally {
      setUpdating(false);
    }
  }, [baseline, projectDir, scope]);

  const checkout = scopeLabel ?? projectDir;
  const running = loading || liveRunning;

  return (
    <div className="haw-review-tab-body haw-quality">
      <div className="haw-quality-toolbar">
        <label>
          Scope
          <select
            value={scope}
            onChange={(event) => setScope(event.target.value as ScopeChoice)}
            disabled={running || updating}
          >
            <option value="changed_files">Changed files</option>
            <option value="project">Whole project</option>
          </select>
        </label>
        <button
          type="button"
          className="haw-mini-btn haw-primary"
          onClick={() => void run()}
          disabled={running || updating || !projectDir}
          aria-busy={running}
        >
          <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} color="currentColor" />
          {running ? 'Running…' : 'Run quality gate'}
        </button>
        <button
          type="button"
          className="haw-mini-btn"
          onClick={() => setConfirmBaseline(true)}
          disabled={!report || updating || running}
          title="Record every current finding as existing debt"
        >
          Record baseline
        </button>
      </div>

      <div className="haw-quality-target" title={checkout}>
        {checkout}
        {!sameProject(checkout, baseline) && (
          <span className="haw-quality-target-sub"> · baseline {baseline}</span>
        )}
      </div>

      {error && (
        <div className="haw-review-empty" style={{ color: 'var(--error)' }}>
          {error}
        </div>
      )}

      {unavailable && (
        <div className="haw-review-empty" data-testid="quality-unavailable">
          The quality gate is not available in this build (an older desktop or a
          remote daemon without it). Review, checks and the rest of the window
          keep working.
        </div>
      )}

      {(liveRunning || liveSummary) && (
        <div className="haw-quality-live" role="status" aria-live="polite">
          {liveRunning ? (
            <>
              <Loader variant="dots" size={3} gap={2} />
              <span>Quality gate running…</span>
            </>
          ) : (
            liveSummary && (
              <span>
                Live run {liveSummary.passed ? 'passed' : `has ${liveSummary.new_findings} new`} ·{' '}
                {liveSummary.findings} finding{liveSummary.findings === 1 ? '' : 's'}
                {liveSummary.baselined > 0 ? ` · ${liveSummary.baselined} baselined` : ''} ·{' '}
                {liveSummary.duration_ms} ms
              </span>
            )
          )}
        </div>
      )}

      {confirmBaseline && report && (
        <div className="haw-quality-confirm" role="alertdialog" aria-label="Confirm baseline update">
          <span>
            Record {report.findings.length} current finding
            {report.findings.length === 1 ? '' : 's'} as existing debt? They stop
            blocking, but every new violation still fails.
          </span>
          <div className="haw-quality-confirm-actions">
            <button
              type="button"
              className="haw-mini-btn haw-primary"
              onClick={() => void updateBaseline()}
              disabled={updating}
            >
              {updating ? 'Recording…' : 'Record baseline'}
            </button>
            <button
              type="button"
              className="haw-mini-btn"
              onClick={() => setConfirmBaseline(false)}
              disabled={updating}
            >
              Cancel
            </button>
          </div>
        </div>
      )}

      {note && <div className="haw-quality-note">{note}</div>}

      {!report && !running && !error && !unavailable && merged.length === 0 && (
        <div className="haw-review-muted">
          Run the gate on demand: cycles and forbidden boundaries, raw style
          literals, oversized files, discovered validators and affected tests.
          Existing debt is baselined, so only new strict violations fail.
        </div>
      )}

      {report && (
        <div className={`haw-quality-summary ${buckets.blockers.length > 0 ? 'fail' : 'ok'}`}>
          <PhosphorIcon
            icon={buckets.blockers.length > 0 ? WarningIcon : ShieldCheckIcon}
            size={14}
            strokeWidth={1.8}
            color="currentColor"
          />
          <span className="haw-quality-verdict">
            {buckets.blockers.length > 0
              ? `${buckets.blockers.length} strict blocker${buckets.blockers.length === 1 ? '' : 's'}`
              : 'Pass'}
          </span>
          <span className="haw-quality-level">{report.level}</span>
          <span>{buckets.advisory.length} advisory</span>
          <span>{buckets.baselined.length} baselined</span>
          <span>{report.duration_ms} ms</span>
          {report.truncated && <span className="haw-quality-truncated">truncated</span>}
        </div>
      )}

      <FindingGroup title="Strict blockers" findings={buckets.blockers} />
      <FindingGroup title="Advisory" findings={buckets.advisory} />
      <FindingGroup title="Baselined (existing debt)" findings={buckets.baselined} />

      {report && merged.length === 0 && (
        <div className="haw-review-muted">No findings in this scope.</div>
      )}

      {report && (
        <>
          <details className="haw-quality-tests">
            <summary>Affected tests ({report.affected_tests.length})</summary>
            {report.affected_tests.length === 0 ? (
              <div className="haw-review-muted">No test files selected.</div>
            ) : (
              <ul>
                {report.affected_tests.slice(0, TEST_RENDER_CAP).map((test) => (
                  <li key={test}>{test}</li>
                ))}
              </ul>
            )}
            {report.affected_tests.length > TEST_RENDER_CAP && (
              <div className="haw-review-muted">
                Showing {TEST_RENDER_CAP} of {report.affected_tests.length}.
              </div>
            )}
          </details>

          <details className="haw-quality-checks">
            <summary>Checks ({report.checks.length})</summary>
            {report.checks.map((check, index) => (
              <div key={`${check.name}:${index}`} className="haw-quality-check-row">
                <span className="haw-quality-check-name">{check.name}</span>
                <span className={`haw-quality-check-status ${check.status}`}>
                  {check.status.replace('_', ' ')}
                </span>
                <span className="haw-quality-check-detail">{check.detail ?? ''}</span>
              </div>
            ))}
          </details>
        </>
      )}
    </div>
  );
}
