import {
  createContext,
  useContext,
  type HTMLAttributes,
  type ReactNode,
} from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  FileIcon as File01Icon,
  FileAudioIcon,
  FileCodeIcon,
  ImageIcon as Image01Icon,
} from '@phosphor-icons/react';
import { cn } from '../../lib/utils';

/**
 * Attachments — the shadcn AI Elements `Attachment` pattern, adapted to HARU.
 *
 * Installed from the shadcn `new-york-v4` registry item
 * (`ui.shadcn.com/r/styles/new-york-v4/attachment.json`) and rewritten to use
 * HARU theme tokens, Hugeicons and the existing `cn` helper. The registry file
 * assumed Tailwind's shadcn palette and added `radix-ui` only for an `asChild`
 * slot this app does not use; neither dependency is needed here.
 */

export type AttachmentState = 'idle' | 'uploading' | 'processing' | 'error' | 'done';

export interface AttachmentData {
  id: string;
  /** Base name shown in the chip. */
  filename: string;
  /** Absolute path included in the prompt. */
  path: string;
  /** `image/png`, `text/typescript`, … used to pick the media icon. */
  mediaType?: string;
  state?: AttachmentState;
  sizeBytes?: number;
  /** Data-URL thumbnail for a composer image chip. Chat turns resolve this lazily. */
  previewUrl?: string;
}

type AttachmentContextValue = {
  data: AttachmentData;
  onRemove?: () => void;
};

const AttachmentContext = createContext<AttachmentContextValue | null>(null);

function useAttachment(): AttachmentContextValue {
  const value = useContext(AttachmentContext);
  if (!value) throw new Error('Attachment parts must be rendered inside <Attachment>');
  return value;
}

export function Attachments({
  children,
  variant = 'inline',
  className,
  ...props
}: HTMLAttributes<HTMLDivElement> & {
  children: ReactNode;
  variant?: 'inline' | 'list' | 'grid';
}) {
  return (
    <div
      className={cn('haru-attachments', className)}
      data-variant={variant}
      role="list"
      aria-label="Attachments"
      {...props}
    >
      {children}
    </div>
  );
}

export function Attachment({
  data,
  onRemove,
  children,
  className,
  ...props
}: HTMLAttributes<HTMLDivElement> & {
  data: AttachmentData;
  onRemove?: () => void;
  children?: ReactNode;
}) {
  return (
    <AttachmentContext.Provider value={{ data, onRemove }}>
      <div
        className={cn('haru-attachment', className)}
        data-state={data.state ?? 'done'}
        role="listitem"
        title={data.path}
        {...props}
      >
        {children}
      </div>
    </AttachmentContext.Provider>
  );
}

function mediaKind(mediaType: string | undefined, filename: string): 'image' | 'audio' | 'code' | 'file' {
  const type = mediaType?.toLowerCase() ?? '';
  if (type.startsWith('image/')) return 'image';
  if (type.startsWith('audio/')) return 'audio';
  if (
    type.includes('javascript') ||
    type.includes('typescript') ||
    type.includes('json') ||
    type.includes('xml') ||
    type.includes('html') ||
    type.includes('css') ||
    /\.(tsx?|jsx?|rs|py|go|java|c|h|cpp|cs|rb|php|swift|kt|sh|ps1|sql|toml|ya?ml|json|css|scss|html|md)$/i.test(
      filename,
    )
  ) {
    return 'code';
  }
  return 'file';
}

export function AttachmentPreview({
  fallbackIcon,
  src,
}: {
  fallbackIcon?: ReactNode;
  /** A loaded thumbnail. Images fall back to the icon while loading. */
  src?: string | null;
}) {
  const { data } = useAttachment();
  const kind = mediaKind(data.mediaType, data.filename);
  if (kind === 'image' && src) {
    return (
      <span className="haru-attachment-media haru-attachment-thumb" aria-hidden>
        <img src={src} alt="" loading="lazy" draggable={false} />
      </span>
    );
  }
  const icon =
    kind === 'image'
      ? Image01Icon
      : kind === 'audio'
        ? FileAudioIcon
        : kind === 'code'
          ? FileCodeIcon
          : File01Icon;

  return (
    <span className="haru-attachment-media" aria-hidden>
      {fallbackIcon ?? <PhosphorIcon icon={icon} size={15} strokeWidth={1.7} color="currentColor" />}
    </span>
  );
}

function formatBytes(bytes: number | undefined): string | null {
  if (!bytes || bytes <= 0) return null;
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function AttachmentInfo({ showMediaType = false }: { showMediaType?: boolean }) {
  const { data } = useAttachment();
  const detail = formatBytes(data.sizeBytes) ?? (showMediaType ? data.mediaType : null);
  return (
    <span className="haru-attachment-info">
      <span className="haru-attachment-name">{data.filename}</span>
      {detail && <span className="haru-attachment-meta">{detail}</span>}
    </span>
  );
}

export function AttachmentRemove({
  label = 'Remove attachment',
  className,
}: {
  label?: string;
  className?: string;
}) {
  const { data, onRemove } = useAttachment();
  if (!onRemove) return null;
  return (
    <button
      type="button"
      className={cn('haru-attachment-remove', className)}
      aria-label={`${label}: ${data.filename}`}
      title={label}
      onClick={(event) => {
        event.stopPropagation();
        onRemove();
      }}
    >
      <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={2} color="currentColor" />
    </button>
  );
}

/** Media types the harness encodes as provider vision inputs. */
const VISION_MEDIA_TYPES = new Set(['image/png', 'image/jpeg', 'image/webp', 'image/gif']);

export function isVisionMediaType(mediaType: string | undefined): boolean {
  return VISION_MEDIA_TYPES.has((mediaType ?? '').toLowerCase());
}

export function formatAttachmentPrompt(attachments: AttachmentData[], text: string): string {
  if (attachments.length === 0) return text;
  // A filename can contain control characters on some filesystems; never let
  // one break the prompt block into an extra instruction line.
  const line = (file: AttachmentData) => `- ${file.path.replace(/[\r\n]/g, ' ')}`;
  const images = attachments.filter((file) => file.mediaType?.toLowerCase().startsWith('image/'));
  const files = attachments.filter((file) => !file.mediaType?.toLowerCase().startsWith('image/'));
  const blocks: string[] = [];
  if (images.length > 0) {
    blocks.push(
      `Attached images (use vision, not text reads):\n${images.map(line).join('\n')}`,
    );
  }
  if (files.length > 0) {
    blocks.push(`Attached files (read these before you start):\n${files.map(line).join('\n')}`);
  }
  return `${blocks.join('\n\n')}\n\n${text}`;
}

/** A best-effort media type from the extension, for the chip icon. */
export function mediaTypeForFile(filename: string): string {
  const ext = filename.split('.').pop()?.toLowerCase() ?? '';
  if (ext === 'svg') return 'image/svg+xml';
  if (['png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'avif'].includes(ext)) {
    return `image/${ext === 'jpg' ? 'jpeg' : ext}`;
  }
  if (['mp3', 'wav', 'ogg', 'm4a', 'flac'].includes(ext)) return `audio/${ext}`;
  if (['mp4', 'mov', 'webm', 'mkv'].includes(ext)) return `video/${ext}`;
  if (['ts', 'tsx', 'js', 'jsx', 'rs', 'py', 'go', 'java', 'c', 'h', 'cpp', 'cs', 'rb', 'php', 'swift', 'kt', 'sh', 'ps1', 'sql', 'toml', 'yaml', 'yml', 'json', 'css', 'scss', 'html', 'md'].includes(ext)) {
    return 'text/plain';
  }
  return 'application/octet-stream';
}

/**
 * Read the attachment metadata the harness projects into a chat turn's
 * `parts.attachments`. Only metadata is stored; the bytes stay on disk.
 */
export function attachmentsFromParts(parts: unknown): AttachmentData[] | undefined {
  if (!parts || typeof parts !== 'object') return undefined;
  const raw = (parts as Record<string, unknown>).attachments;
  if (!Array.isArray(raw)) return undefined;
  const out: AttachmentData[] = [];
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue;
    const row = item as Record<string, unknown>;
    const path = typeof row.path === 'string' ? row.path.trim() : '';
    if (!path) continue;
    const filename = path.split(/[\\/]/).pop() || path;
    const declared = typeof row.media_type === 'string' ? row.media_type : '';
    out.push({
      id: path,
      path,
      filename,
      mediaType: declared || mediaTypeForFile(filename),
      state: 'done',
    });
    if (out.length >= 8) break;
  }
  return out.length > 0 ? out : undefined;
}

/**
 * The path the harness should read. A thread with worktree isolation reads
 * relative to its own checkout, so a project-absolute path would either be
 * refused or read the wrong copy. Null means the file is outside the project
 * and cannot be attached safely.
 */
export function projectRelativePath(root: string | null, path: string): string | null {
  if (!root) return path;
  const normalize = (value: string) => value.replace(/\\/g, '/').replace(/\/+$/, '');
  const base = normalize(root).toLowerCase();
  const target = normalize(path);
  const lower = target.toLowerCase();
  if (lower === base) return '';
  if (!lower.startsWith(`${base}/`)) return null;
  return target.slice(base.length + 1);
}
