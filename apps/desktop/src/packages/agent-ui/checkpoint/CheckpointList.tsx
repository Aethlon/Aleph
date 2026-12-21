import {
  ArrowCounterClockwiseIcon,
  BookmarkSimpleIcon,
  EyeIcon,
  GitBranchIcon,
  PlusIcon,
  TrashIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { StateBlock } from '../../ui/patterns/StateBlock';
import type { ThreadCheckpoint } from '../../../lib/api/checkpoints';
import { relativeTime } from '../shared/format';
import CheckpointBadge from './CheckpointBadge';
import '../agent-ui-controls.css';

/**
 * CheckpointList — the full checkpoint history for one thread.
 *
 * Complete state coverage: loading, load error (with retry), empty (with the
 * create action), and the list itself. Selection is `aria-current`; row
 * actions are separate buttons so no interactive element is nested.
 */
export interface CheckpointListProps {
  checkpoints: ThreadCheckpoint[];
  loading?: boolean;
  error?: string | null;
  selectedId?: string | null;
  onSelect?: (checkpoint: ThreadCheckpoint) => void;
  onOpenDiff?: (checkpoint: ThreadCheckpoint) => void;
  onRestore?: (checkpoint: ThreadCheckpoint) => void;
  onDelete?: (checkpoint: ThreadCheckpoint) => void;
  onRetry?: () => void;
  onCreate?: () => void;
  emptyHint?: string;
  maxHeight?: number;
  className?: string;
}

export default function CheckpointList({
  checkpoints,
  loading = false,
  error = null,
  selectedId = null,
  onSelect,
  onOpenDiff,
  onRestore,
  onDelete,
  onRetry,
  onCreate,
  emptyHint = 'A checkpoint is saved before edits, so any change can be restored.',
  maxHeight = 320,
  className,
}: CheckpointListProps) {
  const createAction = onCreate ? (
    <button type="button" className="haru-au-btn" data-variant="solid" onClick={onCreate}>
      <PhosphorIcon icon={PlusIcon} size={10} strokeWidth={2} color="currentColor" />
      New checkpoint
    </button>
  ) : undefined;

  return (
    <div className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`} style={{ gap: 6 }}>
      <div className="haru-au-inline">
        <span style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 500 }}>
          Checkpoints
        </span>
        <span className="haru-au-meter-value">{checkpoints.length}</span>
        <span className="haru-au-spacer" />
        {onCreate && checkpoints.length > 0 ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            onClick={onCreate}
            aria-label="Create checkpoint"
            title="Create checkpoint"
          >
            <PhosphorIcon icon={PlusIcon} size={10} strokeWidth={2} color="currentColor" />
          </button>
        ) : null}
      </div>

      {loading && checkpoints.length === 0 ? (
        <StateBlock busy icon={<span aria-hidden="true" />} sentence="Loading checkpoints…" />
      ) : error && checkpoints.length === 0 ? (
        <StateBlock
          tone="error"
          icon={<PhosphorIcon icon={WarningCircleIcon} size={16} strokeWidth={1.8} color="currentColor" />}
          sentence={error}
          action={
            onRetry ? (
              <button type="button" className="haru-au-btn" onClick={onRetry}>
                Retry
              </button>
            ) : undefined
          }
        />
      ) : checkpoints.length === 0 ? (
        <StateBlock
          icon={<PhosphorIcon icon={BookmarkSimpleIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="No checkpoints yet."
          hint={emptyHint}
          action={createAction}
        />
      ) : (
        <>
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

          <ul
            className="haru-au-list haru-au-scroll"
            style={{ maxHeight }}
            aria-label="Checkpoints"
          >
            {checkpoints.map((checkpoint) => {
              const selected = checkpoint.id === selectedId;
              const age = relativeTime(checkpoint.created_at_ms);
              const body = (
                <>
                  <span style={{ display: 'inline-flex', flexShrink: 0, color: 'var(--text-faint)' }} aria-hidden="true">
                    <PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.7} color="currentColor" />
                  </span>
                  <span
                    className="haru-au-truncate"
                    style={{
                      color: selected ? 'var(--text-main)' : 'var(--text-muted)',
                      fontSize: 'var(--font-2xs)',
                      fontWeight: selected ? 500 : 400,
                    }}
                  >
                    {checkpoint.label}
                  </span>
                  <CheckpointBadge
                    label={checkpoint.changed_files === 1 ? 'file' : 'files'}
                    count={checkpoint.changed_files}
                    tone="muted"
                  />
                  {checkpoint.branch ? (
                    <span className="haru-au-meter-value haru-au-truncate" title={checkpoint.branch}>
                      {checkpoint.branch}
                    </span>
                  ) : null}
                  {age ? <span className="haru-au-meter-value">{age}</span> : null}
                </>
              );

              return (
                <li key={checkpoint.id} className="haru-au-list-row">
                  {onSelect ? (
                    <button
                      type="button"
                      className="haru-au-row haru-au-list-main"
                      aria-current={selected ? 'true' : undefined}
                      onClick={() => onSelect(checkpoint)}
                    >
                      {body}
                    </button>
                  ) : (
                    <div className="haru-au-row haru-au-list-main" data-selected={selected || undefined}>
                      {body}
                    </div>
                  )}

                  <div className="haru-au-list-actions">
                    {onOpenDiff ? (
                      <button
                        type="button"
                        className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
                        aria-label={`View changes in ${checkpoint.label}`}
                        title="View changes"
                        onClick={() => onOpenDiff(checkpoint)}
                      >
                        <PhosphorIcon icon={EyeIcon} size={11} strokeWidth={1.8} color="currentColor" />
                      </button>
                    ) : null}
                    {onRestore ? (
                      <button
                        type="button"
                        className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
                        aria-label={`Restore ${checkpoint.label}`}
                        title="Restore"
                        onClick={() => onRestore(checkpoint)}
                      >
                        <PhosphorIcon
                          icon={ArrowCounterClockwiseIcon}
                          size={11}
                          strokeWidth={1.8}
                          color="currentColor"
                        />
                      </button>
                    ) : null}
                    {onDelete ? (
                      <button
                        type="button"
                        className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
                        data-tone="danger"
                        aria-label={`Delete ${checkpoint.label}`}
                        title="Delete"
                        onClick={() => onDelete(checkpoint)}
                      >
                        <PhosphorIcon icon={TrashIcon} size={11} strokeWidth={1.8} color="currentColor" />
                      </button>
                    ) : null}
                  </div>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </div>
  );
}
