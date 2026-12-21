import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { TrashIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { MAX_COMMENT_LENGTH, type CanvasComment } from '../model/types';

export interface CommentPinProps {
  comment: CanvasComment;
  index: number;
  zoom: number;
  active: boolean;
  onOpen: () => void;
  onSave: (text: string) => void;
  onDelete: () => void;
  onClose: () => void;
}

/**
 * One comment pin in world space, counter-scaled so it stays the same size on
 * screen at any zoom. The popover edits the note in place; Enter saves,
 * Shift+Enter breaks the line, Escape closes without writing.
 */
export default function CommentPin({
  comment,
  index,
  zoom,
  active,
  onOpen,
  onSave,
  onDelete,
  onClose,
}: CommentPinProps) {
  const [draft, setDraft] = useState(comment.text);
  const fieldRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (!active) return;
    setDraft(comment.text);
    const timer = window.setTimeout(() => fieldRef.current?.focus(), 0);
    return () => window.clearTimeout(timer);
  }, [active, comment.text]);

  const style = {
    left: comment.x,
    top: comment.y,
    '--hp-inv-zoom': 1 / Math.max(0.01, zoom),
  } as CSSProperties;

  return (
    <div className="hp-comment" style={style}>
      <button
        type="button"
        className="hp-comment-pin"
        data-active={active || undefined}
        aria-label={`Comment ${index + 1}${comment.text ? `: ${comment.text}` : ' (empty)'}`}
        aria-expanded={active}
        onClick={(event) => {
          event.stopPropagation();
          onOpen();
        }}
      >
        {index + 1}
      </button>

      {active && (
        <div
          className="hp-comment-popover"
          role="dialog"
          aria-label={`Comment ${index + 1}`}
          onClick={(event) => event.stopPropagation()}
        >
          <textarea
            ref={fieldRef}
            className="hp-comment-field"
            value={draft}
            maxLength={MAX_COMMENT_LENGTH}
            placeholder="Leave a note for the agent…"
            aria-label="Comment text"
            rows={3}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Escape') {
                event.preventDefault();
                event.stopPropagation();
                onClose();
                return;
              }
              if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                if (draft.trim()) onSave(draft.trim());
              }
            }}
          />
          <div className="hp-comment-actions">
            <button
              type="button"
              className="hp-comment-delete"
              aria-label="Delete comment"
              onClick={onDelete}
            >
              <PhosphorIcon icon={TrashIcon} size={12} strokeWidth={1.7} color="currentColor" />
            </button>
            <span className="hp-comment-count">
              {draft.length}/{MAX_COMMENT_LENGTH}
            </span>
            <button type="button" className="hp-btn-ghost" onClick={onClose}>
              Cancel
            </button>
            <button
              type="button"
              className="hp-btn-primary"
              disabled={!draft.trim()}
              onClick={() => onSave(draft.trim())}
            >
              Save
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
