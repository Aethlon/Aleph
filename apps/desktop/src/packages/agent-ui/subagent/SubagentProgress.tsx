import { WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { normalizeExecutionStatus } from '../tool-call/events';
import { ExecutionStatusIcon, ExecutionStatusLabel } from '../shared/StatusIcon';
import { formatDuration, usagePercent } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * SubagentProgress — one sub-agent's lifecycle and step progress.
 *
 * A percentage appears only when both `completed` and `total` are supplied and
 * the total is positive; otherwise the bar is explicitly indeterminate
 * ("progress unavailable") instead of a made-up fill. The six execution states
 * are written as text, and a running agent uses the shared `Loader`.
 */
export interface SubagentProgressProps {
  name?: string;
  status?: string | null;
  completed?: number | null;
  total?: number | null;
  /** The step the agent is on right now. */
  current?: string | null;
  startedAtMs?: number | null;
  elapsedMs?: number | null;
  error?: string | null;
  onOpen?: () => void;
  className?: string;
}

export default function SubagentProgress({
  name = 'Sub-agent',
  status,
  completed,
  total,
  current,
  startedAtMs,
  elapsedMs,
  error,
  onOpen,
  className,
}: SubagentProgressProps) {
  const normalized = normalizeExecutionStatus(status);
  const percent = usagePercent(completed, total);
  const hasCounts =
    typeof completed === 'number' && typeof total === 'number' && total > 0;
  const duration = formatDuration(
    elapsedMs ?? (startedAtMs ? Date.now() - startedAtMs : null),
  );
  const active = normalized === 'running' || normalized === 'pending';

  return (
    <div
      className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`}
      style={{ gap: 5 }}
      role="group"
      aria-label={`${name} progress`}
      aria-busy={normalized === 'running' || undefined}
    >
      <div className="haru-au-inline">
        <ExecutionStatusIcon status={normalized} />
        <span
          className="haru-au-truncate"
          style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 500 }}
        >
          {name}
        </span>
        <ExecutionStatusLabel status={normalized} />
        <span className="haru-au-spacer" />
        {duration ? <span className="haru-au-meter-value">{duration}</span> : null}
        {onOpen ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            onClick={onOpen}
            aria-label={`Open ${name}`}
          >
            Open
          </button>
        ) : null}
      </div>

      <div
        className="haru-au-progress"
        data-unknown={percent === null || undefined}
        data-tone={
          normalized === 'failed' ? 'error' : normalized === 'completed' ? 'success' : undefined
        }
        {...(percent !== null
          ? {
              role: 'progressbar',
              'aria-valuemin': 0,
              'aria-valuemax': 100,
              'aria-valuenow': Math.round(percent),
              'aria-valuetext': hasCounts
                ? `${completed} of ${total} steps`
                : `${Math.round(percent)} percent`,
            }
          : { 'aria-hidden': true })}
      >
        {percent !== null ? (
          <div className="haru-au-progress-fill" style={{ width: `${percent}%` }} />
        ) : null}
      </div>

      <div className="haru-au-progress-meta">
        {percent !== null ? <span>{Math.round(percent)}%</span> : active ? <span>progress unavailable</span> : null}
        {hasCounts ? (
          <span>
            {completed}/{total} steps
          </span>
        ) : null}
        {current ? (
          <span className="haru-au-truncate" title={current}>
            · {current}
          </span>
        ) : null}
      </div>

      {error ? (
        <div className="haru-au-note" data-tone="error">
          <PhosphorIcon icon={WarningCircleIcon} size={12} strokeWidth={1.8} color="currentColor" />
          <span className="haru-au-note-body">{error}</span>
        </div>
      ) : null}
    </div>
  );
}
