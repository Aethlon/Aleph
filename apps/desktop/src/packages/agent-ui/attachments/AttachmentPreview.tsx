import { useEffect, useMemo, useState } from 'react';
import {
  ArrowSquareOutIcon,
  FileIcon,
  ImageIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import { StateBlock } from '../../ui/patterns/StateBlock';
import {
  classifyImageSource,
  externalImageLabel,
} from '../../markdown/imageSource';
import { formatBytes } from '../shared/format';
import type { AttachmentItem } from './AttachmentChip';
import '../agent-ui-controls.css';

/**
 * AttachmentPreview — a larger look at one attachment.
 *
 * Thumbnails obey the same image policy as the chip: inline raster or blob only.
 * A local path is offered to the host viewer, a remote URL is never fetched
 * automatically, and unsupported formats show the policy's own reason. Text
 * content renders only when supplied; an empty file says so.
 */
export interface AttachmentPreviewProps {
  attachment?: AttachmentItem | null;
  content?: string | null;
  loading?: boolean;
  error?: string | null;
  baseDir?: string | null;
  onClose?: () => void;
  onOpen?: (attachment: AttachmentItem) => void;
  onOpenExternal?: (url: string) => void;
  onRemove?: (attachment: AttachmentItem) => void;
  maxHeight?: number;
  className?: string;
}

type ImageState = 'loading' | 'loaded' | 'error';

export default function AttachmentPreview({
  attachment,
  content,
  loading = false,
  error = null,
  baseDir = null,
  onClose,
  onOpen,
  onOpenExternal,
  onRemove,
  maxHeight = 360,
  className,
}: AttachmentPreviewProps) {
  const [imageState, setImageState] = useState<ImageState>('loading');

  useEffect(() => {
    setImageState('loading');
  }, [attachment?.previewUrl]);

  const source = useMemo(
    () => (attachment?.previewUrl ? classifyImageSource(attachment.previewUrl, baseDir) : null),
    [attachment?.previewUrl, baseDir],
  );

  if (!attachment) {
    return (
      <div className={`haru-au${className ? ` ${className}` : ''}`}>
        <StateBlock
          icon={<PhosphorIcon icon={FileIcon} size={16} strokeWidth={1.6} color="currentColor" />}
          sentence="No attachment selected."
        />
      </div>
    );
  }

  const size = formatBytes(attachment.sizeBytes);
  const isImage = (attachment.mediaType ?? '').toLowerCase().startsWith('image/');

  const renderImage = () => {
    if (!source) {
      return (
        <div className="haru-au-note">
          <PhosphorIcon icon={ImageIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-au-note-body">No thumbnail loaded for this image.</span>
        </div>
      );
    }
    if (source.kind === 'inline' || source.kind === 'blob') {
      return (
        <div className="haru-au-figure-frame" style={{ minHeight: 120 }}>
          {imageState !== 'loaded' ? (
            <div className="haru-au-inline" role="status" aria-live="polite" style={{ padding: 16, color: 'var(--text-dim)' }}>
              {imageState === 'loading' ? (
                <>
                  <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
                  <span>Loading image…</span>
                </>
              ) : (
                <>
                  <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="var(--error)" />
                  <span>Image could not be displayed.</span>
                </>
              )}
            </div>
          ) : null}
          <img
            src={source.src}
            alt={attachment.filename}
            loading="lazy"
            draggable={false}
            onLoad={() => setImageState('loaded')}
            onError={() => setImageState('error')}
            style={{
              maxHeight,
              maxWidth: '100%',
              objectFit: 'contain',
              ...(imageState === 'loaded'
                ? {}
                : { position: 'absolute', width: 1, height: 1, opacity: 0, pointerEvents: 'none' }),
            }}
          />
        </div>
      );
    }
    if (source.kind === 'external') {
      const label = externalImageLabel(source.externalUrl ?? attachment.previewUrl ?? '');
      return (
        <div className="haru-au-note" data-tone="warning">
          <PhosphorIcon icon={ImageIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-au-note-body">
            <strong>Remote image not loaded</strong>
            {label} is not fetched automatically.
          </span>
          {onOpenExternal ? (
            <button
              type="button"
              className="haru-au-btn haru-au-btn--sm"
              onClick={() => onOpenExternal(source.externalUrl ?? '')}
            >
              <PhosphorIcon icon={ArrowSquareOutIcon} size={11} strokeWidth={1.8} color="currentColor" />
              Open
            </button>
          ) : null}
        </div>
      );
    }
    if (source.kind === 'local') {
      return (
        <div className="haru-au-note">
          <PhosphorIcon icon={ImageIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-au-note-body">
            <strong>Local image</strong>
            <span className="haru-au-mono" style={{ fontSize: 'var(--font-3xs)', wordBreak: 'break-all' }}>
              {source.path}
            </span>
          </span>
        </div>
      );
    }
    return (
      <div className="haru-au-note" data-tone="warning">
        <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
        <span className="haru-au-note-body">
          <strong>{source.title ?? 'Image not shown'}</strong>
          {source.reason ?? 'This image format is not supported.'}
        </span>
      </div>
    );
  };

  return (
    <section
      className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`}
      style={{ gap: 5 }}
      aria-label={`Preview of ${attachment.filename}`}
    >
      <div className="haru-au-inline">
        <span style={{ display: 'inline-flex', color: 'var(--text-faint)' }} aria-hidden="true">
          <PhosphorIcon icon={FileIcon} size={13} strokeWidth={1.7} color="currentColor" />
        </span>
        <span className="haru-au-truncate" style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', fontWeight: 550 }}>
          {attachment.filename}
        </span>
        {attachment.mediaType ? <span className="haru-au-badge">{attachment.mediaType}</span> : null}
        {size ? <span className="haru-au-meter-value">{size}</span> : null}
        <span className="haru-au-spacer" />
        {onOpen ? (
          <button type="button" className="haru-au-btn haru-au-btn--sm" onClick={() => onOpen(attachment)}>
            Open
          </button>
        ) : null}
        {onRemove ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
            data-tone="danger"
            aria-label={`Remove ${attachment.filename}`}
            title="Remove"
            onClick={() => onRemove(attachment)}
          >
            <PhosphorIcon icon={XIcon} size={11} strokeWidth={1.8} color="currentColor" />
          </button>
        ) : null}
        {onClose ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
            aria-label="Close preview"
            title="Close"
            onClick={onClose}
          >
            <PhosphorIcon icon={XIcon} size={12} strokeWidth={1.8} color="currentColor" />
          </button>
        ) : null}
      </div>

      {attachment.path ? (
        <div className="haru-au-truncate haru-au-mono" style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }} title={attachment.path}>
          {attachment.path}
        </div>
      ) : null}

      {error ? (
        <div className="haru-au-note" data-tone="error" role="alert">
          <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
          <span className="haru-au-note-body">{error}</span>
        </div>
      ) : null}

      {isImage || attachment.previewUrl ? renderImage() : null}

      {loading && content === null ? (
        <div className="haru-au-inline" role="status" aria-live="polite">
          <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
          <span className="haru-au-dim">Loading preview…</span>
        </div>
      ) : null}

      {content !== null && content !== undefined ? (
        content.length === 0 ? (
          <div className="haru-au-note">
            <span className="haru-au-note-body">This file is empty.</span>
          </div>
        ) : (
          <pre className="haru-au-pre haru-au-scroll" style={{ maxHeight }} tabIndex={0} aria-label={`Content of ${attachment.filename}`}>
            {content}
          </pre>
        )
      ) : !isImage && !loading ? (
        <div className="haru-au-note">
          <PhosphorIcon icon={FileIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-au-note-body">No inline preview for this file type.</span>
        </div>
      ) : null}
    </section>
  );
}
