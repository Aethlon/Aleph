import * as React from 'react';
import { cx } from './_control';

export interface LabelProps extends React.LabelHTMLAttributes<HTMLLabelElement> {
  /** Appends the required marker and an assistive hint. */
  required?: boolean;
  disabled?: boolean;
}

/**
 * A standalone form label.
 *
 * Upstream is `@radix-ui/react-label`; that package is not a HARU dependency,
 * so this is a HARU-owned native `<label>` that keeps the same contract:
 * `htmlFor` association, a required marker and a disabled tone.
 */
export const Label = React.forwardRef<HTMLLabelElement, LabelProps>(
  ({ required, disabled, className, style, children, ...props }, ref) => (
    <label
      ref={ref}
      className={cx('haru-label', className)}
      data-disabled={disabled || undefined}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 4,
        fontFamily: 'var(--font-sans)',
        fontSize: 'var(--font-xs)',
        lineHeight: 1.35,
        color: disabled ? 'var(--text-dim)' : 'var(--text-main)',
        cursor: disabled ? 'not-allowed' : 'pointer',
        ...style,
      }}
      {...props}
    >
      {children}
      {required ? (
        <span aria-hidden="true" style={{ color: 'var(--error)' }}>
          *
        </span>
      ) : null}
      {required ? (
        <span
          style={{
            position: 'absolute',
            width: 1,
            height: 1,
            padding: 0,
            margin: -1,
            overflow: 'hidden',
            clip: 'rect(0, 0, 0, 0)',
            whiteSpace: 'nowrap',
            border: 0,
          }}
        >
          (required)
        </span>
      ) : null}
    </label>
  ),
);
Label.displayName = 'Label';
