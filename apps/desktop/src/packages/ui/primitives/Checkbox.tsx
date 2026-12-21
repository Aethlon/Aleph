import * as React from 'react';
import { cx } from './_control';

export interface CheckboxProps extends Omit<React.InputHTMLAttributes<HTMLInputElement>, 'type'> {
  label?: React.ReactNode;
  description?: string;
}

/** Native checkbox with a token-styled box and an associated label. */
export const Checkbox = React.forwardRef<HTMLInputElement, CheckboxProps>(
  ({ label, description, id, className, style, ...props }, ref) => {
    const generated = React.useId();
    const inputId = id ?? generated;
    return (
      <div style={{ display: 'flex', alignItems: 'flex-start', gap: 8, ...style }}>
        <input
          ref={ref}
          id={inputId}
          type="checkbox"
          className={cx('haru-check', className)}
          aria-describedby={description ? `${inputId}-desc` : undefined}
          {...props}
        />
        {label || description ? (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 1 }}>
            {label ? (
              <label
                htmlFor={inputId}
                style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}
              >
                {label}
              </label>
            ) : null}
            {description ? (
              <span
                id={`${inputId}-desc`}
                style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}
              >
                {description}
              </span>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  },
);
Checkbox.displayName = 'Checkbox';
