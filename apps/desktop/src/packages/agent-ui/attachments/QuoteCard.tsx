import { useId, useState, type KeyboardEvent } from 'react';
import { QuotesIcon, XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { basename } from '../shared/format';
import '../agent-ui-controls.css';

/**
 * QuoteCard — a quoted selection shown above the composer.
 *
 * A quote is context, not a message: Enter in the comment field saves the quote
 * and moves focus to the composer. There is deliberately no send path here, so
 * a quote-only prompt can never be sent by this component.
 */
export interface QuoteSource {
  path?: string;
  startLine?: number;
  endLine?: number;
  label?: string;
}

export interface QuoteCardProps {
  quote: string;
  source?: QuoteSource | null;
  comment?: string;
  onCommentChange?: (value: string) => void;
  onSave?: (comment: string) => void;
  onRemove?: () => void;
  onFocusComposer?: () => void;
  disabled?: boolean;
  maxQuoteChars?: number;
  className?: string;
}

function sourceLabel(source: QuoteSource | null | undefined): string | null {
  if (!source) return null;
  if (source.label) return source.label;
  const name = basename(source.path);
  if (!name) return null;
  if (!source.startLine) return name;
  const range =
    source.endLine && source.endLine !== source.startLine
      ? `${source.startLine}–${source.endLine}`
      : `${source.startLine}`;
  return `${name}:${range}`;
}

export default function QuoteCard({
  quote,
  source,
  comment,
  onCommentChange,
  onSave,
  onRemove,
  onFocusComposer,
  disabled = false,
  maxQuoteChars = 320,
  className,
}: QuoteCardProps) {
  const commentId = useId();
  const [expanded, setExpanded] = useState(false);
  const [localComment, setLocalComment] = useState('');

  if (quote.trim().length === 0) return null;

  const value = comment ?? localComment;
  const long = quote.length > maxQuoteChars;
  const shown = long && !expanded ? `${quote.slice(0, maxQuoteChars).trimEnd()}…` : quote;
  const label = sourceLabel(source);

  const setComment = (next: string) => {
    if (comment === undefined) setLocalComment(next);
    onCommentChange?.(next);
  };

  const save = () => {
    if (disabled) return;
    onSave?.(value);
    onFocusComposer?.();
  };

  const handleCommentKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      save();
    }
  };

  return (
    <div
      className={`haru-au haru-au-quote${className ? ` ${className}` : ''}`}
      aria-label="Quoted selection"
    >
      <div className="haru-au-inline">
        <span style={{ display: 'inline-flex', color: 'var(--accent)' }} aria-hidden="true">
          <PhosphorIcon icon={QuotesIcon} size={12} strokeWidth={1.8} color="currentColor" />
        </span>
        <span style={{ color: 'var(--text-dim)', fontSize: 'var(--font-3xs)', letterSpacing: '0.04em', textTransform: 'uppercase' }}>
          Quote
        </span>
        {label ? (
          <span className="haru-au-quote-source haru-au-truncate" title={source?.path ?? label}>
            {label}
          </span>
        ) : null}
        <span className="haru-au-spacer" />
        {long ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            aria-expanded={expanded}
            onClick={() => setExpanded((value) => !value)}
          >
            {expanded ? 'Show less' : 'Show more'}
          </button>
        ) : null}
        {onRemove ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--icon haru-au-btn--sm"
            aria-label="Remove quote"
            title="Remove quote"
            onClick={onRemove}
            disabled={disabled}
          >
            <PhosphorIcon icon={XIcon} size={11} strokeWidth={1.8} color="currentColor" />
          </button>
        ) : null}
      </div>

      <blockquote className="haru-au-quote-text" style={{ margin: 0 }}>
        {shown}
      </blockquote>

      <label htmlFor={commentId} className="haru-au-sr">
        Comment on this quote
      </label>
      <div className="haru-au-quote-comment haru-au-field">
        <textarea
          id={commentId}
          className="haru-au-input"
          rows={1}
          value={value}
          placeholder="Add a comment (optional)…"
          disabled={disabled}
          onChange={(event) => setComment(event.target.value)}
          onKeyDown={handleCommentKeyDown}
        />
      </div>

      <div className="haru-au-inline">
        <span className="haru-au-meter-value" style={{ marginLeft: 0 }}>
          Enter saves · Shift+Enter adds a line
        </span>
        <span className="haru-au-spacer" />
        {onSave ? (
          <button
            type="button"
            className="haru-au-btn haru-au-btn--sm"
            data-variant="solid"
            onClick={save}
            disabled={disabled}
          >
            Save quote
          </button>
        ) : null}
      </div>
    </div>
  );
}
