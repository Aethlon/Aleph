import { ClockCounterClockwiseIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import type { ArtifactVersion } from '../../lib/api/artifacts';
import { formatBytes, formatRelativeTime } from './model';

export interface VersionsPanelProps {
  versions: ArtifactVersion[];
  status: 'idle' | 'loading' | 'ready' | 'error';
  error: string | null;
  readOnly: boolean;
  restoringVersion: number | null;
  onRestore: (version: number) => void;
  onRetry: () => void;
}

export default function VersionsPanel({
  versions,
  status,
  error,
  readOnly,
  restoringVersion,
  onRestore,
  onRetry,
}: VersionsPanelProps) {
  const ordered = [...versions].sort((a, b) => b.version - a.version);

  return (
    <aside className="haru-artifact-versions" aria-label="Artifact versions">
      <header className="haru-artifact-versions-head">
        <PhosphorIcon icon={ClockCounterClockwiseIcon} size={16} strokeWidth={1.7} color="currentColor" />
        <h3 className="haru-artifact-inspector-title">Version timeline</h3>
      </header>

      {status === 'loading' && (
        <div className="haru-artifact-state" role="status" aria-label="Loading versions">
          <p className="haru-artifact-muted">Loading versions…</p>
        </div>
      )}

      {status === 'error' && (
        <div className="haru-artifact-state" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={20} strokeWidth={1.6} color="currentColor" />
          <strong>Could not load versions</strong>
          <p>{error ?? 'The artifact backend is unavailable.'}</p>
          <button type="button" className="haru-artifact-btn" onClick={onRetry}>
            Retry
          </button>
        </div>
      )}

      {status === 'ready' && ordered.length === 0 && (
        <div className="haru-artifact-state">
          <p className="haru-artifact-muted">No saved versions yet.</p>
        </div>
      )}

      {status === 'ready' && ordered.length > 0 && (
        <ol className="haru-artifact-timeline">
          {ordered.map((version) => (
            <li key={version.id} className="haru-artifact-timeline-item">
              <span className="haru-artifact-timeline-dot" aria-hidden="true" />
              <div className="haru-artifact-timeline-body">
                <div className="haru-artifact-timeline-head">
                  <strong>v{version.version}</strong>
                  <span className="haru-artifact-muted">{formatRelativeTime(version.created_at_ms)}</span>
                </div>
                <span className="haru-artifact-timeline-title">{version.title}</span>
                <span className="haru-artifact-list-meta">
                  {version.renderer} · {formatBytes(version.source.length)}
                </span>
                {!readOnly && (
                  <button
                    type="button"
                    className="haru-artifact-btn"
                    onClick={() => onRestore(version.version)}
                    disabled={restoringVersion !== null}
                  >
                    {restoringVersion === version.version ? 'Restoring…' : `Restore v${version.version}`}
                  </button>
                )}
              </div>
            </li>
          ))}
        </ol>
      )}
    </aside>
  );
}
