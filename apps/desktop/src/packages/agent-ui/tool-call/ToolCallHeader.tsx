import type { Icon } from '@phosphor-icons/react';
import { CaretRightIcon, WrenchIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { normalizeExecutionStatus } from './events';
import { ExecutionStatusIcon, ExecutionStatusLabel } from '../shared/StatusIcon';
import { formatDuration } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * ToolCallHeader — one tool line: icon, tool name, argument summary, the
 * lifecycle state and an optional duration.
 *
 * Status is folded through `normalizeExecutionStatus`, so a stopped run reads
 * "cancelled" and a denied approval reads "denied" - never a generic "failed".
 * The state is always written as text beside the icon, never colour alone.
 */
export interface ToolCallHeaderProps {
  tool: string;
  status: string | null | undefined;
  /** Short argument preview (path, query, command). */
  detail?: string | null;
  durationMs?: number | null;
  expanded?: boolean;
  onToggle?: () => void;
  controlsId?: string;
  icon?: Icon;
  className?: string;
}

export default function ToolCallHeader({
  tool,
  status,
  detail,
  durationMs,
  expanded = false,
  onToggle,
  controlsId,
  icon = WrenchIcon,
  className,
}: ToolCallHeaderProps) {
  const normalized = normalizeExecutionStatus(status);
  const duration = formatDuration(durationMs);

  const content = (
    <>
      <span style={{ display: 'inline-flex', flexShrink: 0, color: 'var(--text-faint)' }} aria-hidden="true">
        <PhosphorIcon icon={icon} size={13} strokeWidth={1.7} color="currentColor" />
      </span>
      <span className="haru-au-tool-name">{tool || 'tool'}</span>
      {detail ? <span className="haru-au-tool-summary">{detail}</span> : null}
      <span className="haru-au-spacer" />
      <ExecutionStatusIcon status={normalized} />
      <ExecutionStatusLabel status={normalized} />
      {duration ? <span className="haru-au-tool-duration">{duration}</span> : null}
      {onToggle ? (
        <span className="haru-au-reasoning-caret" data-open={expanded} aria-hidden="true">
          <PhosphorIcon icon={CaretRightIcon} size={10} strokeWidth={1.8} color="currentColor" />
        </span>
      ) : null}
    </>
  );

  if (!onToggle) {
    return (
      <div className={`haru-au-tool-head${className ? ` ${className}` : ''}`} data-status={normalized}>
        {content}
      </div>
    );
  }

  return (
    <button
      type="button"
      className={`haru-au-tool-head${className ? ` ${className}` : ''}`}
      data-status={normalized}
      aria-expanded={expanded}
      aria-controls={controlsId}
      aria-label={`${tool || 'Tool'} call, ${normalized}. ${expanded ? 'Hide' : 'Show'} details.`}
      onClick={onToggle}
    >
      {content}
    </button>
  );
}
