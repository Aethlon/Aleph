import type { ReactNode } from 'react';
import { FileTextIcon, WarningCircleIcon, XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { StateBlock } from '../../ui/patterns/StateBlock';
import { Markdown } from '../../../components/chat/render-markdown';
import type { Artifact } from '../../../store/artifactStore';
import ArtifactActions from './ArtifactActions';
import '../agent-ui-controls.css';

/**
 * ArtifactPreview — one artifact's content.
 *
 * Markdown goes through the shared renderer. Every state is explicit: nothing
 * selected, loading, load error, no content yet and an empty file each read as
 * themselves instead of a blank pane. Actions are injected or supplied by the
 * host through the same ArtifactActions row.
 */
export interface ArtifactPreviewProps {
  artifact?: Artifact | null;
  content?: string | null;
  loading?: boolean;
  error?: string | null;
  onRetry?: () => void;
  onClose?: () => void;
  baseDir?: string | null;
  /** Replaces the default action row entirely. */
  actions?: ReactNode;
  onOpen?: (artifact: Artifact) => void;
  onDownload?: (artifact: Artifact) => void;
  onReveal?: (artifact: Artifact) => void;
  onDelete?: (artifact: Artifact) => void;
  maxHeight?: number;
  className?: string;
}

export default function ArtifactPreview({
  artifact,
  content,
  loading = false,
  error = null,
  onRetry,
  onClose,
  baseDir = null,
  actions,
  onOpen,
  onDownload,
  onReveal,
  onDelete,
  maxHeight = 460,
  className,
}: ArtifactPreviewProps) {
  if (!artifact) {
    return (
      <div className={`haru-au${className ? ` ${className}` : ''}`}>
        <StateBlock
          icon={<PhosphorIcon icon={FileTextIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="Select an artifact to preview."
        />
      </div>
    );
  }

  const title = artifact.title || artifact.path.split(/[\\/]/).pop() || 'Artifact';
  const hasContent = typeof content === 'string';

  return (
    <section
      className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`}
      style={{ gap: 4 }}
      aria-label={`Preview of ${title}`}
    >
      <div className="haru-au-inline">
        <span style={{ display: 'inline-flex', color: 'var(--text-faint)' }} aria-hidden="true">
          <PhosphorIcon icon={FileTextIcon} size={13} strokeWidth={1.7} color="currentColor" />
        </span>
        <span className="haru-au-truncate" style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 550 }}>
          {title}
        </span>
        <span className="haru-au-badge">{artifact.type}</span>
        <span className="haru-au-spacer" />

        {actions ?? (
          <ArtifactActions
            artifact={artifact}
            onOpen={onOpen}
            onDownload={onDownload}
            onReveal={onReveal}
            onDelete={onDelete}
            busy={loading}
          />
        )}

        {onClose ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
            aria-label="Close preview"
            title="Close preview"
            onClick={onClose}
          >
            <PhosphorIcon icon={XIcon} size={12} strokeWidth={1.8} color="currentColor" />
          </button>
        ) : null}
      </div>

      <div className="haru-au-truncate haru-au-mono" style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }} title={artifact.path}>
        {artifact.path}
      </div>

      {error ? (
        <div className="haru-au-note" data-tone="error" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
          <span className="haru-au-note-body">{error}</span>
          {onRetry ? (
            <button type="button" className="haru-au-btn haru-au-btn--sm" onClick={onRetry}>
              Retry
            </button>
          ) : null}
        </div>
      ) : null}

      {loading && !hasContent ? (
        <StateBlock busy icon={<span aria-hidden="true" />} sentence="Loading artifact…" />
      ) : !hasContent ? (
        <StateBlock
          icon={<PhosphorIcon icon={FileTextIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="No preview loaded."
          action={
            onRetry ? (
              <button type="button" className="haru-au-btn" onClick={onRetry}>
                Load preview
              </button>
            ) : undefined
          }
        />
      ) : content.trim().length === 0 ? (
        <StateBlock
          icon={<PhosphorIcon icon={FileTextIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="This artifact is empty."
        />
      ) : (
        <div className="haru-au-scroll" style={{ maxHeight }} aria-busy={loading || undefined}>
          <Markdown variant="document" baseDir={baseDir}>
            {content}
          </Markdown>
        </div>
      )}
    </section>
  );
}
