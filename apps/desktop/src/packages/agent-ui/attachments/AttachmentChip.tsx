import {
  FileAudioIcon,
  FileCodeIcon,
  FileIcon,
  FilePdfIcon,
  ImageIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import { classifyImageSource } from '../../markdown/imageSource';
import { formatBytes } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * AttachmentItem is the display shape the harness projects for an attachment.
 * It is structurally compatible with `AttachmentData` in
 * `components/ai-elements/attachments` but stays local so the package does not
 * depend on a surface's component tree.
 */
export type AttachmentState = 'idle' | 'uploading' | 'processing' | 'error' | 'done';

export interface AttachmentItem {
  id: string;
  filename: string;
  path?: string;
  mediaType?: string;
  state?: AttachmentState;
  sizeBytes?: number;
  /** Thumbnail for a composer image chip. */
  previewUrl?: string;
  error?: string;
}

function mediaKind(mediaType: string | undefined, filename: string): 'image' | 'audio' | 'code' | 'pdf' | 'file' {
  const type = mediaType?.toLowerCase() ?? '';
  if (type.startsWith('image/')) return 'image';
  if (type.startsWith('audio/')) return 'audio';
  if (type === 'application/pdf' || /\.pdf$/i.test(filename)) return 'pdf';
  if (
    type.includes('javascript') ||
    type.includes('typescript') ||
    type.includes('json') ||
    type.includes('xml') ||
    type.includes('html') ||
    type.includes('css') ||
    /\.(tsx?|jsx?|rs|py|go|java|c|h|cpp|cs|rb|php|swift|kt|sh|ps1|sql|toml|ya?ml|json|css|scss|html|md)$/i.test(filename)
  ) {
    return 'code';
  }
  return 'file';
}

function iconFor(kind: ReturnType<typeof mediaKind>) {
  switch (kind) {
    case 'image':
      return ImageIcon;
    case 'audio':
      return FileAudioIcon;
    case 'code':
      return FileCodeIcon;
    case 'pdf':
      return FilePdfIcon;
    default:
      return FileIcon;
  }
}

/**
 * AttachmentChip — one compact attachment.
 *
 * A thumbnail renders only when the existing image policy accepts it as an
 * inline raster or a same-document blob; SVG, remote and oversized images fall
 * back to the type icon. Upload/processing/error states are explicit, and the
 * remove control is a sibling button, never nested inside another button.
 */
export interface AttachmentChipProps {
  attachment: AttachmentItem;
  onRemove?: (attachment: AttachmentItem) => void;
  onOpen?: (attachment: AttachmentItem) => void;
  compact?: boolean;
  disabled?: boolean;
  className?: string;
}

export default function AttachmentChip({
  attachment,
  onRemove,
  onOpen,
  compact = false,
  disabled = false,
  className,
}: AttachmentChipProps) {
  const kind = mediaKind(attachment.mediaType, attachment.filename);
  const size = formatBytes(attachment.sizeBytes);
  const state = attachment.state ?? 'done';
  const safeThumb = attachment.previewUrl
    ? classifyImageSource(attachment.previewUrl, null)
    : null;
  const thumbSrc =
    kind === 'image' && safeThumb && (safeThumb.kind === 'inline' || safeThumb.kind === 'blob')
      ? safeThumb.src
      : null;

  const label = attachment.error
    ? `${attachment.filename}: ${attachment.error}`
    : attachment.path ?? attachment.filename;

  return (
    <span
      className={`haru-au-chip${className ? ` ${className}` : ''}`}
      data-state={state}
      title={label}
    >
      {thumbSrc ? (
        <img
          src={thumbSrc}
          alt=""
          aria-hidden="true"
          draggable={false}
          style={{ width: 16, height: 16, borderRadius: 'var(--radius-sm)', objectFit: 'cover', flexShrink: 0 }}
        />
      ) : (
        <span aria-hidden="true" style={{ display: 'inline-flex', flexShrink: 0 }}>
          <PhosphorIcon icon={iconFor(kind)} size={12} strokeWidth={1.7} color="currentColor" />
        </span>
      )}

      {onOpen ? (
        <button
          type="button"
          className="haru-au-truncate"
          onClick={() => onOpen(attachment)}
          aria-label={`Open ${attachment.filename}`}
          disabled={disabled}
          style={{
            minWidth: 0,
            maxWidth: compact ? 120 : 200,
            padding: 0,
            border: 'none',
            background: 'transparent',
            color: 'inherit',
            font: 'inherit',
            cursor: 'pointer',
            textAlign: 'left',
          }}
        >
          {attachment.filename}
        </button>
      ) : (
        <span className="haru-au-truncate" style={{ maxWidth: compact ? 120 : 200 }}>
          {attachment.filename}
        </span>
      )}

      {!compact && size ? <span className="haru-au-meter-value">{size}</span> : null}

      {state === 'uploading' || state === 'processing' ? (
        <>
          <Loader size={2} gap={1} style={{ color: 'var(--accent)', flexShrink: 0 }} />
          <span className="haru-au-sr">{state}</span>
        </>
      ) : state === 'error' ? (
        <span
          role="img"
          aria-label={attachment.error ?? 'Attachment failed'}
          title={attachment.error ?? 'Attachment failed'}
          style={{ display: 'inline-flex', flexShrink: 0, color: 'var(--error)' }}
        >
          <PhosphorIcon icon={WarningCircleIcon} size={11} strokeWidth={2} color="currentColor" />
        </span>
      ) : null}

      {onRemove ? (
        <button
          type="button"
          className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
          aria-label={`Remove ${attachment.filename}`}
          title="Remove"
          disabled={disabled}
          onClick={(event) => {
            event.stopPropagation();
            onRemove(attachment);
          }}
          style={{ width: 18, height: 18, flexShrink: 0 }}
        >
          <PhosphorIcon icon={XIcon} size={9} strokeWidth={2} color="currentColor" />
        </button>
      ) : null}
    </span>
  );
}
