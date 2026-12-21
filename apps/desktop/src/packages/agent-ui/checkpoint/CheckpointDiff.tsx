import { GitDiffIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { StateBlock } from '../../ui/patterns/StateBlock';
import type {
  CheckpointDiff as CheckpointDiffData,
  CheckpointDiffFile,
} from '../../../lib/api/checkpoints';
import '../agent-ui-controls.css';

/**
 * CheckpointDiff — the per-file summary of a checkpoint against the workspace.
 *
 * Complete states: loading, error (with retry), nothing loaded, no changes, and
 * the file list. Totals come from the backend, never from a guess; a binary
 * file says so instead of claiming zero lines.
 */
export interface CheckpointDiffProps {
  diff?: CheckpointDiffData | null;
  loading?: boolean;
  error?: string | null;
  onRetry?: () => void;
  onOpenFile?: (file: CheckpointDiffFile) => void;
  maxHeight?: number;
  emptyHint?: string;
  className?: string;
}

function statusLetter(status: string): string {
  const value = status.toLowerCase();
  if (value.includes('add') || value.includes('creat') || value === 'a') return 'A';
  if (value.includes('del') || value.includes('remov') || value === 'd') return 'D';
  if (value.includes('rename') || value === 'r') return 'R';
  return 'M';
}

export default function CheckpointDiff({
  diff,
  loading = false,
  error = null,
  onRetry,
  onOpenFile,
  maxHeight = 320,
  emptyHint = 'Changes made since this checkpoint appear here.',
  className,
}: CheckpointDiffProps) {
  return (
    <div className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`} style={{ gap: 6 }}>
      <div className="haru-au-inline">
        <span style={{ display: 'inline-flex', color: 'var(--text-faint)' }} aria-hidden="true">
          <PhosphorIcon icon={GitDiffIcon} size={12} strokeWidth={1.7} color="currentColor" />
        </span>
        <span style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 500 }}>
          Changes since checkpoint
        </span>
        <span className="haru-au-spacer" />
        {diff ? (
          <>
            <span className="haru-au-diff-totals" aria-label={`${diff.additions} additions, ${diff.deletions} deletions`}>
              <span className="is-add">+{diff.additions}</span>
              <span className="is-del">−{diff.deletions}</span>
            </span>
            <span className="haru-au-meter-value">
              {diff.files.length} file{diff.files.length === 1 ? '' : 's'}
            </span>
          </>
        ) : null}
      </div>

      {loading && !diff ? (
        <StateBlock busy icon={<span aria-hidden="true" />} sentence="Loading checkpoint diff…" />
      ) : error && !diff ? (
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
      ) : !diff ? (
        <StateBlock
          icon={<PhosphorIcon icon={GitDiffIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="No diff loaded."
          hint={emptyHint}
          action={
            onRetry ? (
              <button type="button" className="haru-au-btn" onClick={onRetry}>
                Load diff
              </button>
            ) : undefined
          }
        />
      ) : diff.files.length === 0 ? (
        <StateBlock
          icon={<PhosphorIcon icon={GitDiffIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="No changes since this checkpoint."
          hint="The workspace still matches the snapshot."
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

          <ul className="haru-au-list haru-au-scroll" style={{ maxHeight }} aria-label="Files changed since checkpoint">
            {diff.files.map((file) => {
              const letter = statusLetter(file.status);
              const content = (
                <>
                  <span
                    className="haru-au-mono"
                    aria-hidden="true"
                    style={{
                      flexShrink: 0,
                      width: 12,
                      color:
                        letter === 'A'
                          ? 'var(--success)'
                          : letter === 'D'
                            ? 'var(--error)'
                            : 'var(--warning)',
                      fontSize: 'var(--font-3xs)',
                      fontWeight: 600,
                    }}
                  >
                    {letter}
                  </span>
                  <span className="haru-au-truncate" style={{ color: 'var(--text-muted)', fontSize: 'var(--font-2xs)' }}>
                    {file.path}
                  </span>
                  <span className="haru-au-spacer" />
                  {file.binary ? (
                    <span className="haru-au-badge" data-tone="muted">
                      binary
                    </span>
                  ) : (
                    <span className="haru-au-diff-totals">
                      <span className="is-add">+{file.additions}</span>
                      <span className="is-del">−{file.deletions}</span>
                    </span>
                  )}
                  <span className="haru-au-sr">{file.status}</span>
                </>
              );
              return (
                <li key={file.path} className="haru-au-list-row">
                  {onOpenFile ? (
                    <button
                      type="button"
                      className="haru-au-row haru-au-list-main"
                      onClick={() => onOpenFile(file)}
                      aria-label={`Open diff for ${file.path}`}
                    >
                      {content}
                    </button>
                  ) : (
                    <div className="haru-au-row haru-au-list-main">{content}</div>
                  )}
                </li>
              );
            })}
          </ul>
        </>
      )}
    </div>
  );
}
