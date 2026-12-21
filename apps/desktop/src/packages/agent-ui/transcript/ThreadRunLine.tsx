import {
  CheckCircleIcon,
  ClockIcon,
  StopCircleIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import './transcript-lines.css';

export type ThreadRunOutcome = 'completed' | 'failed' | 'stopped' | 'interrupted';

const LABELS: Record<ThreadRunOutcome, string> = {
  completed: 'Run completed',
  failed: 'Run failed',
  stopped: 'Run stopped',
  interrupted: 'Run interrupted',
};

const ICONS = {
  completed: CheckCircleIcon,
  failed: WarningCircleIcon,
  stopped: StopCircleIcon,
  interrupted: ClockIcon,
} as const;

/**
 * Map a durable session/thread status to the row it deserves, or null.
 *
 * `stopped` is deliberately its own outcome: the person ended the run, which
 * is not a failure. An unknown status returns null instead of guessing, so the
 * transcript never claims a terminal state the backend did not report.
 */
export function threadRunOutcome(status: string | null | undefined): ThreadRunOutcome | null {
  const value = (status ?? '').trim().toLowerCase();
  if (value === 'completed' || value === 'done' || value === 'success' || value === 'succeeded') {
    return 'completed';
  }
  if (value === 'failed' || value === 'error') return 'failed';
  if (value === 'aborted' || value === 'cancelled' || value === 'canceled' || value === 'stopped') {
    return 'stopped';
  }
  if (
    value === 'interrupted' ||
    value === 'suspended' ||
    value === 'paused' ||
    value === 'abandoned' ||
    value === 'timeout' ||
    value === 'timed_out'
  ) {
    return 'interrupted';
  }
  return null;
}

/**
 * The terminal line of a run. It is a transcript row, not a bubble, and it
 * states the outcome even when the run saved no assistant text.
 */
export default function ThreadRunLine({
  outcome,
  reason,
  noReply = false,
}: {
  outcome: ThreadRunOutcome;
  reason?: string | null;
  noReply?: boolean;
}) {
  const Icon = ICONS[outcome];
  return (
    <div className="haru-thread-run-line" data-outcome={outcome} role="note">
      <span className="haru-thread-run-line-icon" aria-hidden="true">
        <Icon size={12} weight="bold" />
      </span>
      <span className="haru-thread-run-line-label">{LABELS[outcome]}</span>
      {reason && <span className="haru-thread-run-line-reason">{' · '}{reason}</span>}
      {noReply && <span className="haru-thread-run-line-reason">{' · '}No reply was saved.</span>}
    </div>
  );
}
