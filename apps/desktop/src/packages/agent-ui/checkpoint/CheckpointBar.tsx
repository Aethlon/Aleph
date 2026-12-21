import { BookmarkSimpleIcon, PlusIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import type { ThreadCheckpoint } from '../../../lib/api/checkpoints';
import { relativeTime } from '../shared/format';
import CheckpointBadge from './CheckpointBadge';
import '../agent-ui-controls.css';

/**
 * CheckpointBar — the always-visible checkpoint strip for a thread header.
 *
 * It shows the newest checkpoint (or an honest "none yet" line), a count that
 * opens the full list, and the three actions the backend supports. Errors are
 * reported inline with a retry; a busy restore never hides what is happening.
 */
export interface CheckpointBarProps {
  checkpoint?: ThreadCheckpoint | null;
  count?: number;
  busy?: boolean;
  error?: string | null;
  onOpenList?: () => void;
  onOpenDiff?: (checkpoint: ThreadCheckpoint) => void;
  onRestore?: (checkpoint: ThreadCheckpoint) => void;
  onCreate?: () => void;
  onRetry?: () => void;
  className?: string;
}

export default function CheckpointBar({
  checkpoint,
  count,
  busy = false,
  error,
  onOpenList,
  onOpenDiff,
  onRestore,
  onCreate,
  onRetry,
  className,
}: CheckpointBarProps) {
  const age = relativeTime(checkpoint?.created_at_ms);

  return (
    <div className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`} style={{ gap: 4 }}>
      <div className="haru-au-inline">
        <span style={{ display: 'inline-flex', color: 'var(--text-faint)' }} aria-hidden="true">
          <PhosphorIcon icon={BookmarkSimpleIcon} size={13} strokeWidth={1.7} color="currentColor" />
        </span>
        <span style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 500 }}>
          Checkpoint
        </span>

        {checkpoint ? (
          <>
            <span className="haru-au-truncate" style={{ color: 'var(--text-muted)', fontSize: 'var(--font-2xs)' }}>
              {checkpoint.label}
            </span>
            <CheckpointBadge
              label={checkpoint.changed_files === 1 ? 'file' : 'files'}
              count={checkpoint.changed_files}
              tone="muted"
            />
            {age ? <span className="haru-au-meter-value">{age}</span> : null}
          </>
        ) : (
          <span style={{ color: 'var(--text-dim)', fontSize: 'var(--font-2xs)' }}>
            No checkpoints yet
          </span>
        )}

        {onOpenList && (count ?? 0) > 1 ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            onClick={onOpenList}
            aria-label={`Show all ${count} checkpoints`}
          >
            {count}
          </button>
        ) : null}

        <span className="haru-au-spacer" />

        {busy ? <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} /> : null}

        {checkpoint && onOpenDiff ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            onClick={() => onOpenDiff(checkpoint)}
            disabled={busy}
          >
            Changes
          </button>
        ) : null}
        {checkpoint && onRestore ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            onClick={() => onRestore(checkpoint)}
            disabled={busy}
          >
            Restore
          </button>
        ) : null}
        {onCreate ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            onClick={onCreate}
            disabled={busy}
          >
            <PhosphorIcon icon={PlusIcon} size={10} strokeWidth={2} color="currentColor" />
            New
          </button>
        ) : null}
      </div>

      {error ? (
        <div className="haru-au-note" data-tone="error" role="alert">
          <span className="haru-au-note-body">{error}</span>
          {onRetry ? (
            <button type="button" className="haru-au-btn haru-au-btn--sm" onClick={onRetry}>
              Retry
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
