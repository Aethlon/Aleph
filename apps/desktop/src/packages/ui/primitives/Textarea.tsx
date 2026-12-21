import * as React from 'react';
import { cx } from './_control';

export interface TextareaProps extends React.TextareaHTMLAttributes<HTMLTextAreaElement> {
  label?: string;
  error?: string;
}

/** Multi-line input with the same label/error contract as Input. */
export const Textarea = React.forwardRef<HTMLTextAreaElement, TextareaProps>(
  ({ label, error, id, className, style, ...props }, ref) => {
    const generated = React.useId();
    const inputId = id ?? generated;
    const errorId = error ? `${inputId}-error` : undefined;
    return (
      <div style={{ display: 'flex', flexDirection: 'column', gap: 4, width: '100%' }}>
        {label ? (
          <label
            htmlFor={inputId}
            style={{
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-muted)',
              letterSpacing: '0.05em',
              textTransform: 'uppercase',
            }}
          >
            {label}
          </label>
        ) : null}
        <textarea
          ref={ref}
          id={inputId}
          aria-invalid={error ? true : undefined}
          aria-describedby={errorId}
          className={cx('haru-control', 'haru-textarea', className)}
          style={style}
          {...props}
        />
        {error ? (
          <span id={errorId} style={{ fontSize: 'var(--font-3xs)', color: 'var(--error)' }}>
            {error}
          </span>
        ) : null}
      </div>
    );
  },
);
Textarea.displayName = 'Textarea';
