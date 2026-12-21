import { BrainIcon, CaretRightIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import { formatDuration, formatTokens } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * ReasoningHeader — the one-line "Thinking" trace label.
 *
 * Metrics are rendered only when the caller supplies them; there is no
 * invented duration, token count or thinking level. When `onToggle` is given
 * the row becomes a real disclosure button.
 */
export type ReasoningStatus = 'idle' | 'running' | 'complete';

export interface ReasoningHeaderProps {
  title?: string;
  status?: ReasoningStatus;
  durationMs?: number | null;
  tokenCount?: number | null;
  level?: string | null;
  expanded?: boolean;
  onToggle?: () => void;
  controlsId?: string;
  className?: string;
}

export default function ReasoningHeader({
  title = 'Thinking',
  status = 'idle',
  durationMs,
  tokenCount,
  level,
  expanded = false,
  onToggle,
  controlsId,
  className,
}: ReasoningHeaderProps) {
  const duration = formatDuration(durationMs);
  const tokens = formatTokens(tokenCount);
  const statusLabel = status === 'running' ? 'reasoning' : status === 'complete' ? 'done' : null;

  const content = (
    <>
      <span style={{ display: 'inline-flex', color: 'var(--text-faint)' }} aria-hidden="true">
        <PhosphorIcon icon={BrainIcon} size={13} strokeWidth={1.7} color="currentColor" />
      </span>
      <span className="haru-au-reasoning-title">{title}</span>
      {status === 'running' ? (
        <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
      ) : null}
      {statusLabel ? <span className="haru-au-reasoning-meta">{statusLabel}</span> : null}
      {level ? <span className="haru-au-reasoning-meta">{level}</span> : null}
      {duration ? <span className="haru-au-reasoning-meta">{duration}</span> : null}
      {tokens ? <span className="haru-au-reasoning-meta">{tokens} tok</span> : null}
      {onToggle ? (
        <span className="haru-au-reasoning-caret" data-open={expanded} aria-hidden="true">
          <PhosphorIcon icon={CaretRightIcon} size={11} strokeWidth={1.8} color="currentColor" />
        </span>
      ) : null}
    </>
  );

  if (!onToggle) {
    return <div className={`haru-au-reasoning-head${className ? ` ${className}` : ''}`}>{content}</div>;
  }

  return (
    <button
      type="button"
      className={`haru-au-reasoning-head${className ? ` ${className}` : ''}`}
      aria-expanded={expanded}
      aria-controls={controlsId}
      aria-label={`${expanded ? 'Hide' : 'Show'} ${title.toLowerCase()}`}
      onClick={onToggle}
    >
      {content}
    </button>
  );
}
