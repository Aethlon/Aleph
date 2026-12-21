import { FileTextIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { StateBlock } from '../../ui/patterns/StateBlock';
import type { Artifact, ArtifactLoadState } from '../../../store/artifactStore';
import { formatBytes, relativeTime } from '../shared/format';
import ArtifactActions from './ArtifactActions';
import '../agent-ui-controls.css';

/**
 * ArtifactList — the artifacts a thread produced.
 *
 * Complete states: loading, error, empty (with one action) and the list. The
 * row body selects; open/delete live in separate sibling buttons, so nothing
 * interactive is nested. Type, size and age render only when known.
 */
export interface ArtifactListProps {
  artifacts: Artifact[];
  status?: ArtifactLoadState;
  error?: string | null;
  selectedPath?: string | null;
  onSelect?: (artifact: Artifact) => void;
  onOpen?: (artifact: Artifact) => void;
  onDelete?: (artifact: Artifact) => void;
  onRetry?: () => void;
  onCreate?: () => void;
  emptyHint?: string;
  maxHeight?: number;
  className?: string;
}

const TYPE_TONE: Record<string, string> = {
  plan: 'accent',
  design: 'success',
  analysis: 'warning',
};

export default function ArtifactList({
  artifacts,
  status = 'idle',
  error = null,
  selectedPath = null,
  onSelect,
  onOpen,
  onDelete,
  onRetry,
  onCreate,
  emptyHint = 'Plans, designs and analyses the agent writes appear here.',
  maxHeight = 320,
  className,
}: ArtifactListProps) {
  const loading = status === 'loading';

  return (
    <div className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`} style={{ gap: 6 }}>
      <div className="haru-au-inline">
        <span style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 500 }}>
          Artifacts
        </span>
        <span className="haru-au-meter-value">{artifacts.length}</span>
      </div>

      {loading && artifacts.length === 0 ? (
        <StateBlock busy icon={<span aria-hidden="true" />} sentence="Loading artifacts…" />
      ) : error && artifacts.length === 0 ? (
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
      ) : artifacts.length === 0 ? (
        <StateBlock
          icon={<PhosphorIcon icon={FileTextIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="No artifacts yet."
          hint={emptyHint}
          action={
            onCreate ? (
              <button type="button" className="haru-au-btn" onClick={onCreate}>
                New artifact
              </button>
            ) : undefined
          }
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

          <ul className="haru-au-list haru-au-scroll" style={{ maxHeight }} aria-label="Artifacts">
            {artifacts.map((artifact) => {
              const selected = selectedPath === artifact.path;
              const size = formatBytes(artifact.size);
              const age = relativeTime(artifact.createdAt);
              const body = (
                <>
                  <span style={{ display: 'inline-flex', flexShrink: 0, color: 'var(--text-faint)' }} aria-hidden="true">
                    <PhosphorIcon icon={FileTextIcon} size={12} strokeWidth={1.7} color="currentColor" />
                  </span>
                  <span
                    className="haru-au-truncate"
                    style={{
                      color: selected ? 'var(--text-main)' : 'var(--text-muted)',
                      fontSize: 'var(--font-2xs)',
                      fontWeight: selected ? 500 : 400,
                    }}
                  >
                    {artifact.title || artifact.path.split(/[\\/]/).pop() || 'Artifact'}
                  </span>
                  <span className="haru-au-badge" data-tone={TYPE_TONE[artifact.type] ?? 'muted'}>
                    {artifact.type}
                  </span>
                  {size ? <span className="haru-au-meter-value">{size}</span> : null}
                  {age ? <span className="haru-au-meter-value">{age}</span> : null}
                </>
              );
              return (
                <li key={artifact.path} className="haru-au-list-row">
                  {onSelect ? (
                    <button
                      type="button"
                      className="haru-au-row haru-au-list-main"
                      aria-current={selected ? 'true' : undefined}
                      onClick={() => onSelect(artifact)}
                      title={artifact.path}
                    >
                      {body}
                    </button>
                  ) : (
                    <div className="haru-au-row haru-au-list-main" data-selected={selected || undefined} title={artifact.path}>
                      {body}
                    </div>
                  )}
                  <div className="haru-au-list-actions">
                    <ArtifactActions artifact={artifact} onOpen={onOpen} onDelete={onDelete} />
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
