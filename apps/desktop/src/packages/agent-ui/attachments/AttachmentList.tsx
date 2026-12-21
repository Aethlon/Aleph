import { PaperclipIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import AttachmentChip, { type AttachmentItem } from './AttachmentChip';
import '../agent-ui-controls.css';

/**
 * AttachmentList — a set of attachments in one of three densities.
 *
 * Empty is a quiet sentence (or nothing at all when the host opts out with
 * `emptyLabel={null}`). `max` truncates the visible chips and the overflow chip
 * carries the hidden names in its title; `onShowAll` makes it actionable.
 */
export interface AttachmentListProps {
  attachments: AttachmentItem[];
  variant?: 'inline' | 'list' | 'grid';
  max?: number;
  onRemove?: (attachment: AttachmentItem) => void;
  onOpen?: (attachment: AttachmentItem) => void;
  onShowAll?: () => void;
  emptyLabel?: string | null;
  label?: string;
  compact?: boolean;
  disabled?: boolean;
  className?: string;
}

export default function AttachmentList({
  attachments,
  variant = 'inline',
  max,
  onRemove,
  onOpen,
  onShowAll,
  emptyLabel = 'No attachments.',
  label = 'Attachments',
  compact = false,
  disabled = false,
  className,
}: AttachmentListProps) {
  if (attachments.length === 0) {
    if (emptyLabel === null) return null;
    return (
      <div className={`haru-au haru-au-note${className ? ` ${className}` : ''}`}>
        <PhosphorIcon icon={PaperclipIcon} size={12} strokeWidth={1.7} color="currentColor" />
        <span className="haru-au-note-body">{emptyLabel}</span>
      </div>
    );
  }

  const visible = max !== undefined && max >= 0 ? attachments.slice(0, max) : attachments;
  const hidden = attachments.length - visible.length;

  const listStyle =
    variant === 'list'
      ? { flexDirection: 'column' as const, gap: 2 }
      : variant === 'grid'
        ? { display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(180px, 1fr))', gap: 4 }
        : { flexDirection: 'row' as const, flexWrap: 'wrap' as const, gap: 4 };

  return (
    <ul
      className={`haru-au-list${className ? ` ${className}` : ''}`}
      style={listStyle}
      aria-label={label}
    >
      {visible.map((attachment) => (
        <li key={attachment.id} style={{ minWidth: 0 }}>
          <AttachmentChip
            attachment={attachment}
            onRemove={onRemove}
            onOpen={onOpen}
            compact={compact}
            disabled={disabled}
          />
        </li>
      ))}
      {hidden > 0 ? (
        <li style={{ minWidth: 0 }}>
          {onShowAll ? (
            <button
              type="button"
              className="haru-au-chip"
              onClick={onShowAll}
              title={attachments
                .slice(visible.length)
                .map((attachment) => attachment.filename)
                .join(', ')}
              aria-label={`Show ${hidden} more attachment${hidden === 1 ? '' : 's'}`}
            >
              +{hidden} more
            </button>
          ) : (
            <span
              className="haru-au-chip"
              title={attachments
                .slice(visible.length)
                .map((attachment) => attachment.filename)
                .join(', ')}
            >
              +{hidden} more
            </span>
          )}
        </li>
      ) : null}
    </ul>
  );
}
