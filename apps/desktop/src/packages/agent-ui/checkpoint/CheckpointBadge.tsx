import type { Icon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import '../agent-ui-controls.css';

/**
 * CheckpointBadge — a compact, toneable label for a checkpoint fact
 * (file count, kind, branch, age). The optional count is folded into the
 * accessible name so it is announced once, not twice.
 */
export type CheckpointBadgeTone = 'default' | 'accent' | 'success' | 'warning' | 'error' | 'muted';

export interface CheckpointBadgeProps {
  label: string;
  tone?: CheckpointBadgeTone;
  icon?: Icon;
  count?: number | null;
  title?: string;
  className?: string;
}

export default function CheckpointBadge({
  label,
  tone = 'default',
  icon,
  count,
  title,
  className,
}: CheckpointBadgeProps) {
  const accessible = count !== null && count !== undefined ? `${label}, ${count}` : label;
  return (
    <span
      className={`haru-au-badge${className ? ` ${className}` : ''}`}
      data-tone={tone}
      title={title ?? accessible}
      aria-label={accessible}
    >
      {icon ? (
        <span aria-hidden="true" style={{ display: 'inline-flex' }}>
          <PhosphorIcon icon={icon} size={9} strokeWidth={1.9} color="currentColor" />
        </span>
      ) : null}
      <span>{label}</span>
      {count !== null && count !== undefined ? <span aria-hidden="true">· {count}</span> : null}
    </span>
  );
}
