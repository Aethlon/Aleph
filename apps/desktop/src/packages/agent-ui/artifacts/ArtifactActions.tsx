import { useEffect, useRef, useState } from 'react';
import type { Icon } from '@phosphor-icons/react';
import {
  CheckIcon,
  CopyIcon,
  DownloadSimpleIcon,
  EyeIcon,
  FolderOpenIcon,
  TrashIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import type { Artifact } from '../../../store/artifactStore';
import '../agent-ui-controls.css';

/**
 * ArtifactActions — the action row for one artifact.
 *
 * Only actions the host wired up are rendered, so a surface never shows a dead
 * button. Copy has its own idle/copied/failed state; every icon-only control
 * carries an aria-label and a title. While `busy` the row is disabled and says
 * so with the shared running indicator.
 */
export interface ArtifactActionsProps {
  artifact?: Artifact | null;
  onOpen?: (artifact: Artifact) => void;
  onCopyPath?: (artifact: Artifact) => void;
  onCopyContent?: (artifact: Artifact) => void | Promise<void>;
  onDownload?: (artifact: Artifact) => void;
  onReveal?: (artifact: Artifact) => void;
  onDelete?: (artifact: Artifact) => void;
  disabled?: boolean;
  busy?: boolean;
  orientation?: 'row' | 'column';
  className?: string;
}

type CopyState = 'idle' | 'copied' | 'error';

function ActionButton({
  label,
  icon,
  onClick,
  disabled,
  tone,
}: {
  label: string;
  icon: Icon;
  onClick: () => void;
  disabled?: boolean;
  tone?: 'danger';
}) {
  return (
    <button
      type="button"
      className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
      data-tone={tone}
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
    >
      <PhosphorIcon icon={icon} size={12} strokeWidth={1.8} color="currentColor" />
    </button>
  );
}

export default function ArtifactActions({
  artifact,
  onOpen,
  onCopyPath,
  onCopyContent,
  onDownload,
  onReveal,
  onDelete,
  disabled = false,
  busy = false,
  orientation = 'row',
  className,
}: ArtifactActionsProps) {
  const [copy, setCopy] = useState<CopyState>('idle');
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );

  const markCopy = (state: CopyState) => {
    setCopy(state);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopy('idle'), 1800);
  };

  const copyContent = async () => {
    if (!artifact) return;
    try {
      if (onCopyContent) {
        await onCopyContent(artifact);
      } else if (artifact.content !== undefined) {
        if (!navigator.clipboard?.writeText) throw new Error('Clipboard unavailable');
        await navigator.clipboard.writeText(artifact.content);
      } else {
        throw new Error('No content');
      }
      markCopy('copied');
    } catch {
      markCopy('error');
    }
  };

  const name = artifact?.title ?? 'artifact';
  const inert = disabled || busy || !artifact;
  const hasActions =
    Boolean(onOpen) ||
    Boolean(onCopyPath) ||
    Boolean(onCopyContent) ||
    Boolean(onDownload) ||
    Boolean(onReveal) ||
    Boolean(onDelete) ||
    Boolean(artifact && artifact.content !== undefined);

  if (!hasActions && !busy) return null;

  const copyLabel =
    copy === 'copied' ? 'Content copied' : copy === 'error' ? 'Copy failed' : `Copy content of ${name}`;

  return (
    <div
      className={`haru-au haru-au-inline${className ? ` ${className}` : ''}`}
      style={{
        flexDirection: orientation === 'column' ? 'column' : 'row',
        alignItems: orientation === 'column' ? 'stretch' : 'center',
        gap: 1,
      }}
      role="group"
      aria-label={`Actions for ${name}`}
      aria-busy={busy || undefined}
    >
      {busy ? <Loader size={3} gap={2} style={{ color: 'var(--accent)', marginRight: 4 }} /> : null}

      {onOpen ? (
        <ActionButton
          label={`Open ${name}`}
          icon={EyeIcon}
          disabled={inert}
          onClick={() => artifact && onOpen(artifact)}
        />
      ) : null}

      {onCopyPath ? (
        <ActionButton
          label={`Copy path of ${name}`}
          icon={CopyIcon}
          disabled={inert}
          onClick={() => artifact && onCopyPath(artifact)}
        />
      ) : null}

      {onCopyContent || (artifact && artifact.content !== undefined) ? (
        <button
          type="button"
          className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
          aria-label={copyLabel}
          title={copyLabel}
          disabled={inert}
          onClick={() => void copyContent()}
        >
          <PhosphorIcon
            icon={copy === 'copied' ? CheckIcon : copy === 'error' ? WarningCircleIcon : CopyIcon}
            size={12}
            strokeWidth={1.8}
            color={
              copy === 'copied'
                ? 'var(--success)'
                : copy === 'error'
                  ? 'var(--error)'
                  : 'currentColor'
            }
          />
        </button>
      ) : null}

      {onDownload ? (
        <ActionButton
          label={`Download ${name}`}
          icon={DownloadSimpleIcon}
          disabled={inert}
          onClick={() => artifact && onDownload(artifact)}
        />
      ) : null}

      {onReveal ? (
        <ActionButton
          label={`Reveal ${name} in folder`}
          icon={FolderOpenIcon}
          disabled={inert}
          onClick={() => artifact && onReveal(artifact)}
        />
      ) : null}

      {onDelete ? (
        <ActionButton
          label={`Delete ${name}`}
          icon={TrashIcon}
          tone="danger"
          disabled={inert}
          onClick={() => artifact && onDelete(artifact)}
        />
      ) : null}

      <span className="haru-au-sr" role="status" aria-live="polite">
        {copy === 'copied' ? 'Content copied to clipboard' : copy === 'error' ? 'Copy failed' : ''}
      </span>
    </div>
  );
}
