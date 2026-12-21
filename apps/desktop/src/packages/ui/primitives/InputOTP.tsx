import * as React from 'react';
import { cx } from './_control';
import './input-otp.css';

export interface InputOTPProps {
  /** Number of slots. Defaults to 6. */
  length?: number;
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  /** Called once when every slot is filled. */
  onComplete?: (value: string) => void;
  /** Per-character validator. Defaults to any character. */
  pattern?: RegExp;
  disabled?: boolean;
  autoFocus?: boolean;
  /** Render slots as password fields. */
  mask?: boolean;
  /** Insert a separator every N slots. 0 disables grouping. */
  groupSize?: number;
  inputMode?: 'numeric' | 'text' | 'tel';
  id?: string;
  ariaLabel?: string;
  ariaDescribedBy?: string;
  invalid?: boolean;
  className?: string;
  style?: React.CSSProperties;
}

/**
 * One-time-code input.
 *
 * Upstream shadcn `InputOTP` wraps the `input-otp` package; that package is not
 * a HARU dependency, so this is a HARU-owned implementation. It handles
 * paste (distributed from the first slot), Backspace/Delete, arrow/Home/End
 * movement and focus advance, and exposes each slot as its own labelled input
 * so screen readers can announce "character N of M".
 */
export function InputOTP({
  length = 6,
  value,
  defaultValue,
  onChange,
  onComplete,
  pattern,
  disabled = false,
  autoFocus = false,
  mask = false,
  groupSize = 0,
  inputMode = 'numeric',
  id,
  ariaLabel,
  ariaDescribedBy,
  invalid = false,
  className,
  style,
}: InputOTPProps) {
  const [internal, setInternal] = React.useState(defaultValue ?? '');
  const current = value ?? internal;
  const slots = React.useMemo(
    () => Array.from({ length }, (_, index) => current[index] ?? ''),
    [current, length],
  );
  const inputs = React.useRef<Array<HTMLInputElement | null>>([]);

  const accepts = React.useCallback(
    (char: string) => {
      if (!pattern) return true;
      const probe = new RegExp(pattern.source, pattern.flags.replace('g', ''));
      return probe.test(char);
    },
    [pattern],
  );

  const focusSlot = React.useCallback(
    (index: number) => {
      const target = Math.min(Math.max(index, 0), length - 1);
      const node = inputs.current[target];
      node?.focus();
      node?.select();
    },
    [length],
  );

  const commit = React.useCallback(
    (next: string[]) => {
      const joined = next.join('').slice(0, length);
      if (joined === current) return;
      if (value === undefined) setInternal(joined);
      onChange?.(joined);
      if (joined.length === length) onComplete?.(joined);
    },
    [current, length, onChange, onComplete, value],
  );

  React.useEffect(() => {
    if (autoFocus) focusSlot(0);
  }, [autoFocus, focusSlot]);

  const handleChange = (index: number, raw: string) => {
    const chars = Array.from(raw).filter(accepts);
    if (!chars.length) {
      const next = [...slots];
      next[index] = '';
      commit(next);
      return;
    }
    const next = [...slots];
    const firstEmpty = next.findIndex((slot) => !slot);
    // Typing into a later empty slot fills the first gap so the value stays
    // contiguous (the public value is a plain string).
    let cursor = firstEmpty >= 0 && index > firstEmpty ? firstEmpty : index;
    for (const char of chars) {
      if (cursor >= length) break;
      next[cursor] = char;
      cursor += 1;
    }
    commit(next);
    focusSlot(cursor);
  };

  const handleKeyDown = (index: number, event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Backspace') {
      event.preventDefault();
      const next = [...slots];
      if (next[index]) {
        next[index] = '';
        commit(next);
        focusSlot(index);
      } else if (index > 0) {
        next[index - 1] = '';
        commit(next);
        focusSlot(index - 1);
      }
      return;
    }
    if (event.key === 'Delete') {
      event.preventDefault();
      const next = [...slots];
      next[index] = '';
      commit(next);
      return;
    }
    if (event.key === 'ArrowLeft') {
      event.preventDefault();
      focusSlot(index - 1);
      return;
    }
    if (event.key === 'ArrowRight') {
      event.preventDefault();
      focusSlot(index + 1);
      return;
    }
    if (event.key === 'Home') {
      event.preventDefault();
      focusSlot(0);
      return;
    }
    if (event.key === 'End') {
      event.preventDefault();
      focusSlot(length - 1);
    }
  };

  const handlePaste = (event: React.ClipboardEvent<HTMLInputElement>) => {
    event.preventDefault();
    const chars = Array.from(event.clipboardData.getData('text'))
      .filter(accepts)
      .slice(0, length);
    if (!chars.length) return;
    const next = Array.from({ length }, (_, index) => chars[index] ?? '');
    commit(next);
    focusSlot(Math.min(chars.length, length - 1));
  };

  const nodes: React.ReactNode[] = [];
  for (let index = 0; index < length; index += 1) {
    if (groupSize > 0 && index > 0 && index % groupSize === 0) {
      nodes.push(
        <span key={`separator-${index}`} className="haru-otp-separator" aria-hidden="true">
          –
        </span>,
      );
    }
    nodes.push(
      <input
        key={index}
        ref={(node) => {
          inputs.current[index] = node;
        }}
        id={index === 0 ? id : undefined}
        className="haru-otp-slot"
        data-filled={slots[index] ? 'true' : undefined}
        type={mask ? 'password' : 'text'}
        inputMode={inputMode}
        autoComplete={index === 0 ? 'one-time-code' : 'off'}
        maxLength={1}
        value={slots[index]}
        disabled={disabled}
        aria-label={`${ariaLabel ?? 'One-time code'} character ${index + 1} of ${length}`}
        aria-describedby={ariaDescribedBy}
        aria-invalid={invalid || undefined}
        onChange={(event) => handleChange(index, event.target.value)}
        onKeyDown={(event) => handleKeyDown(index, event)}
        onPaste={handlePaste}
        onFocus={(event) => event.currentTarget.select()}
      />,
    );
  }

  return (
    <div
      role="group"
      aria-label={ariaLabel ?? 'One-time code'}
      aria-describedby={ariaDescribedBy}
      data-invalid={invalid || undefined}
      className={cx('haru-otp', className)}
      style={style}
    >
      {nodes}
    </div>
  );
}
