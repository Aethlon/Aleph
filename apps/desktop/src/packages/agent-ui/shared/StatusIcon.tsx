import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import {
  CheckCircleIcon,
  ClockIcon,
  MinusCircleIcon,
  ProhibitIcon,
  XCircleIcon,
} from '@phosphor-icons/react';
import type { ExecutionStatus } from '../tool-call/events';

/**
 * One visual + textual vocabulary for the six execution states.
 *
 * The icon is always decorative: every row that shows it also renders the
 * label, so state is never communicated by colour alone.
 */
export interface ExecutionStatusMeta {
  label: string;
  color: string;
  hint: string;
}

export const EXECUTION_STATUS_META: Record<ExecutionStatus, ExecutionStatusMeta> = {
  pending: { label: 'pending', color: 'var(--text-faint)', hint: 'Queued, not started yet.' },
  running: { label: 'running', color: 'var(--accent)', hint: 'In progress.' },
  completed: { label: 'completed', color: 'var(--success)', hint: 'Finished successfully.' },
  failed: { label: 'failed', color: 'var(--error)', hint: 'The run errored.' },
  denied: { label: 'denied', color: 'var(--warning)', hint: 'Approval was denied.' },
  cancelled: { label: 'cancelled', color: 'var(--text-dim)', hint: 'Stopped before finishing.' },
};

export function ExecutionStatusIcon({
  status,
  size = 13,
}: {
  status: ExecutionStatus;
  size?: number;
}) {
  if (status === 'running') {
    return (
      <span className="haru-au-status-icon" aria-hidden="true">
        <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
      </span>
    );
  }
  const meta = EXECUTION_STATUS_META[status];
  const icon =
    status === 'completed'
      ? CheckCircleIcon
      : status === 'failed'
        ? XCircleIcon
        : status === 'denied'
          ? ProhibitIcon
          : status === 'cancelled'
            ? MinusCircleIcon
            : ClockIcon;
  return (
    <span className="haru-au-status-icon" aria-hidden="true">
      <PhosphorIcon icon={icon} size={size} strokeWidth={1.8} color={meta.color} />
    </span>
  );
}

export function ExecutionStatusLabel({
  status,
  className,
}: {
  status: ExecutionStatus;
  className?: string;
}) {
  const meta = EXECUTION_STATUS_META[status];
  return (
    <span
      className={className ? `haru-au-status-label ${className}` : 'haru-au-status-label'}
      data-status={status}
      style={{ color: meta.color }}
      title={meta.hint}
    >
      {meta.label}
    </span>
  );
}
