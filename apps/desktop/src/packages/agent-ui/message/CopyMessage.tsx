import { useEffect, useRef, useState } from 'react';
import { CheckIcon, CopyIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import '../agent-ui-controls.css';

/**
 * CopyMessage — the single copy action kept at the end of the final turn.
 *
 * Per-code-block copy was removed from the transcript on purpose; this is the
 * one control, with three honest outcomes (idle / copied / failed) that are
 * announced to assistive tech instead of silently flipping an icon.
 */
export type CopyMessageState = 'idle' | 'copied' | 'error';

export interface CopyMessageProps {
  text: string;
  label?: string;
  copiedLabel?: string;
  errorLabel?: string;
  disabled?: boolean;
  /** Custom clipboard writer (e.g. a backend command). Defaults to the browser. */
  onCopy?: (text: string) => void | Promise<void>;
  onStateChange?: (state: CopyMessageState) => void;
  className?: string;
}

export default function CopyMessage({
  text,
  label = 'Copy',
  copiedLabel = 'Copied',
  errorLabel = 'Copy failed',
  disabled = false,
  onCopy,
  onStateChange,
  className,
}: CopyMessageProps) {
  const [state, setState] = useState<CopyMessageState>('idle');
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );

  useEffect(() => {
    onStateChange?.(state);
  }, [state, onStateChange]);

  const update = (next: CopyMessageState) => {
    setState(next);
    if (timer.current) clearTimeout(timer.current);
    if (next !== 'idle') {
      timer.current = setTimeout(() => setState('idle'), 1800);
    }
  };

  const copy = async () => {
    if (disabled || text.length === 0) return;
    try {
      if (onCopy) {
        await onCopy(text);
      } else if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
      } else {
        throw new Error('Clipboard is not available');
      }
      update('copied');
    } catch {
      update('error');
    }
  };

  const current = state === 'copied' ? copiedLabel : state === 'error' ? errorLabel : label;
  const icon =
    state === 'copied' ? CheckIcon : state === 'error' ? WarningCircleIcon : CopyIcon;

  return (
    <button
      type="button"
      className={`haru-au-btn${className ? ` ${className}` : ''}`}
      data-tone={state === 'error' ? 'danger' : undefined}
      onClick={() => void copy()}
      disabled={disabled || text.length === 0}
      title={text.length === 0 ? 'Nothing to copy' : current}
    >
      <PhosphorIcon
        icon={icon}
        size={12}
        strokeWidth={1.8}
        color={state === 'copied' ? 'var(--success)' : state === 'error' ? 'var(--error)' : 'currentColor'}
      />
      <span>{current}</span>
      <span className="haru-au-sr" role="status" aria-live="polite">
        {state === 'copied' ? 'Copied to clipboard' : state === 'error' ? 'Copy failed' : ''}
      </span>
    </button>
  );
}
