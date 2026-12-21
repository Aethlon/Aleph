import { useEffect, useId, useRef, useState } from 'react';
import { ArrowCounterClockwiseIcon, CheckCircleIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import type { CheckpointRestoreResult, ThreadCheckpoint } from '../../../lib/api/checkpoints';
import { relativeTime } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * CheckpointRestore — a destructive confirm that cannot fire by accident.
 *
 * Restore rewrites the workspace, so it takes two explicit decisions: open the
 * panel, then tick the acknowledgement. Cancel is focused on open and Escape
 * cancels. The backend saves a pre-restore checkpoint; the success state says
 * so instead of implying the restore is irreversible.
 */
export interface CheckpointRestoreProps {
  checkpoint: ThreadCheckpoint | null;
  /** Defaults to true: render only when the host decides to show the panel. */
  open?: boolean;
  onRestore: (checkpoint: ThreadCheckpoint) => void | Promise<void>;
  onCancel: () => void;
  busy?: boolean;
  error?: string | null;
  result?: CheckpointRestoreResult | null;
  className?: string;
}

export default function CheckpointRestore({
  checkpoint,
  open = true,
  onRestore,
  onCancel,
  busy = false,
  error = null,
  result = null,
  className,
}: CheckpointRestoreProps) {
  const titleId = useId();
  const descId = useId();
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [acknowledged, setAcknowledged] = useState(false);

  useEffect(() => {
    setAcknowledged(false);
  }, [checkpoint?.id]);

  useEffect(() => {
    if (open && checkpoint && !result) cancelRef.current?.focus();
  }, [open, checkpoint, result]);

  if (!checkpoint || !open) return null;

  const age = relativeTime(checkpoint.created_at_ms);

  return (
    <div
      className={`haru-au haru-au-dialog${className ? ` ${className}` : ''}`}
      role="alertdialog"
      aria-labelledby={titleId}
      aria-describedby={descId}
      onKeyDown={(event) => {
        if (event.key === 'Escape' && !busy) {
          event.stopPropagation();
          onCancel();
        }
      }}
    >
      <div className="haru-au-dialog-title" id={titleId}>
        <PhosphorIcon
          icon={result ? CheckCircleIcon : ArrowCounterClockwiseIcon}
          size={14}
          strokeWidth={1.8}
          color={result ? 'var(--success)' : 'var(--warning)'}
        />
        {result ? 'Checkpoint restored' : 'Restore checkpoint'}
      </div>

      <div className="haru-au-dialog-body" id={descId}>
        <div style={{ color: 'var(--text-main)', fontWeight: 500, marginBottom: 3 }}>
          {checkpoint.label}
        </div>
        <div>
          {checkpoint.changed_files} file{checkpoint.changed_files === 1 ? '' : 's'}
          {age ? ` · ${age}` : ''}
          {checkpoint.branch ? ` · ${checkpoint.branch}` : ''}
        </div>
        {!result ? (
          <div style={{ marginTop: 5 }}>
            Files in the workspace are replaced with this snapshot. A “before restoring”
            checkpoint is saved first, so the restore can be undone from the list.
          </div>
        ) : null}
      </div>

      {result ? (
        <div className="haru-au-note" data-tone="success">
          <PhosphorIcon icon={CheckCircleIcon} size={13} strokeWidth={1.8} color="var(--success)" />
          <span className="haru-au-note-body">
            Restored {result.restored} file{result.restored === 1 ? '' : 's'}
            {result.removed > 0 ? `, removed ${result.removed}` : ''}. A pre-restore checkpoint was
            saved.
          </span>
        </div>
      ) : (
        <>
          {error ? (
            <div className="haru-au-note" data-tone="error" role="alert">
              <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
              <span className="haru-au-note-body">{error}</span>
            </div>
          ) : null}

          <label className="haru-au-check">
            <input
              type="checkbox"
              checked={acknowledged}
              disabled={busy}
              onChange={(event) => setAcknowledged(event.target.checked)}
            />
            <span>I understand this replaces files in the workspace.</span>
          </label>
        </>
      )}

      <div className="haru-au-dialog-actions">
        {result ? (
          <button type="button" className="haru-au-btn" data-variant="solid" onClick={onCancel}>
            Close
          </button>
        ) : (
          <>
            <button
              ref={cancelRef}
              type="button"
              className="haru-au-btn"
              onClick={onCancel}
              disabled={busy}
            >
              Cancel
            </button>
            <button
              type="button"
              className="haru-au-btn"
              data-tone="danger"
              data-variant="solid"
              disabled={!acknowledged || busy}
              onClick={() => void onRestore(checkpoint)}
            >
              {busy ? (
                <>
                  <Loader size={3} gap={2} style={{ color: 'var(--error)' }} />
                  Restoring…
                </>
              ) : (
                'Restore checkpoint'
              )}
            </button>
          </>
        )}
      </div>
    </div>
  );
}
