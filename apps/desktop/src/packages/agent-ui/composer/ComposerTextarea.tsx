import {
  useCallback,
  useEffect,
  useId,
  useRef,
  type KeyboardEvent,
} from 'react';
import { DictationGhost } from '../../../components/dictation/DictationGhost';
import '../agent-ui-controls.css';

/**
 * ComposerTextarea — the bare, controlled input a composer host owns.
 *
 * It does the one thing every composer needs identically: grow with its
 * content up to a bound, submit on Enter, keep Shift+Enter for a newline, and
 * never submit while an IME composition is active. Mentions, slash actions and
 * send/stop controls stay in the host; this is only the field.
 */
export interface ComposerTextareaProps {
  value: string;
  onChange: (value: string) => void;
  /** Enter without Shift, or the host's explicit submit path. */
  onSubmit?: (value: string) => void;
  onEscape?: () => void;
  disabled?: boolean;
  /** A run is in flight: the field stays usable for steering. */
  busy?: boolean;
  placeholder?: string;
  ariaLabel?: string;
  minRows?: number;
  maxHeight?: number;
  maxLength?: number;
  autoFocus?: boolean;
  /** Validation text; also flips `aria-invalid`. */
  error?: string | null;
  id?: string;
  className?: string;
  /** Live dictation preview rendered after the draft; never part of value. */
  ghostText?: string;
}

export default function ComposerTextarea({
  value,
  onChange,
  onSubmit,
  onEscape,
  disabled = false,
  busy = false,
  placeholder,
  ariaLabel,
  minRows = 1,
  maxHeight = 220,
  maxLength,
  autoFocus = false,
  error = null,
  id,
  className,
  ghostText = '',
}: ComposerTextareaProps) {
  const ref = useRef<HTMLTextAreaElement>(null);
  const generatedId = useId();
  const fieldId = id ?? generatedId;
  const errorId = `${fieldId}-error`;
  const countId = `${fieldId}-count`;

  const resize = useCallback(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(el.scrollHeight, maxHeight)}px`;
  }, [maxHeight]);

  useEffect(() => {
    resize();
  }, [value, resize]);

  useEffect(() => {
    if (autoFocus) ref.current?.focus();
  }, [autoFocus]);

  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Escape') {
      onEscape?.();
      return;
    }
    if (
      event.key === 'Enter' &&
      !event.shiftKey &&
      !event.metaKey &&
      !event.ctrlKey &&
      !event.nativeEvent.isComposing
    ) {
      event.preventDefault();
      if (disabled || value.trim().length === 0) return;
      onSubmit?.(value);
    }
  };

  const describedBy =
    [error ? errorId : null, maxLength ? countId : null].filter(Boolean).join(' ') || undefined;

  return (
    <div className={`haru-au haru-au-stack${className ? ` ${className}` : ''}`} style={{ gap: 3 }}>
      <div className="haru-au-field">
        <label htmlFor={fieldId} className="haru-au-sr">
          {ariaLabel ?? placeholder ?? 'Message'}
        </label>
        <div className="haru-dictation-ghost-host">
          <textarea
            id={fieldId}
            ref={ref}
            className="haru-au-input haru-au-scroll"
            rows={minRows}
            value={value}
            placeholder={placeholder}
            disabled={disabled}
            maxLength={maxLength}
            aria-invalid={error ? true : undefined}
            aria-describedby={describedBy}
            onChange={(event) => onChange(event.target.value)}
            onKeyDown={handleKeyDown}
            style={{ minHeight: 34 }}
          />
          <DictationGhost textareaRef={ref} value={value} ghost={ghostText} className="haru-au-input" />
        </div>
      </div>

      {error || maxLength ? (
        <div className="haru-au-inline" style={{ padding: '0 2px' }}>
          {error ? (
            <span id={errorId} role="alert" style={{ color: 'var(--error)', fontSize: 'var(--font-3xs)' }}>
              {error}
            </span>
          ) : null}
          {maxLength ? (
            <span
              id={countId}
              className="haru-au-meter-value"
              style={{ marginLeft: 'auto' }}
            >
              {value.length}/{maxLength}
            </span>
          ) : null}
          {busy ? (
            <span className="haru-au-meter-value" style={{ color: 'var(--accent)' }}>
              steering
            </span>
          ) : null}
        </div>
      ) : busy ? (
        <div className="haru-au-inline" style={{ padding: '0 2px' }}>
          <span className="haru-au-meter-value" style={{ color: 'var(--accent)' }}>
            a run is active — messages steer it
          </span>
        </div>
      ) : null}
    </div>
  );
}
