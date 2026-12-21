import * as React from 'react';
import { cx } from './_control';

export interface RadioOption {
  value: string;
  label: React.ReactNode;
  description?: string;
  disabled?: boolean;
}

export interface RadioGroupProps {
  options: readonly RadioOption[];
  value?: string;
  onValueChange?: (value: string) => void;
  name?: string;
  label?: string;
  orientation?: 'vertical' | 'horizontal';
  className?: string;
  style?: React.CSSProperties;
}

/** Native radio group with a shared name, legend and token-styled inputs. */
export function RadioGroup({
  options,
  value,
  onValueChange,
  name,
  label,
  orientation = 'vertical',
  className,
  style,
}: RadioGroupProps) {
  const generated = React.useId();
  const groupName = name ?? generated;
  // Uncontrolled fallback: a radio group with no `value` still has to move its
  // dot. Without this, `checked={value === option.value}` pinned every option
  // to false and the click did nothing visible.
  const [internal, setInternal] = React.useState('');
  const current = value ?? internal;
  const select = (next: string) => {
    if (value === undefined) setInternal(next);
    onValueChange?.(next);
  };
  return (
    <fieldset
      className={cx(className)}
      style={{
        border: 0,
        padding: 0,
        margin: 0,
        display: 'flex',
        flexDirection: orientation === 'horizontal' ? 'row' : 'column',
        gap: 8,
        ...style,
      }}
    >
      {label ? (
        <legend
          style={{
            padding: 0,
            marginBottom: 4,
            fontSize: 'var(--font-3xs)',
            color: 'var(--text-muted)',
            letterSpacing: '0.05em',
            textTransform: 'uppercase',
          }}
        >
          {label}
        </legend>
      ) : null}
      {options.map((option) => {
        const id = `${groupName}-${option.value}`;
        const descriptionId = option.description ? `${id}-description` : undefined;
        return (
          <div key={option.value} style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
            <input
              id={id}
              type="radio"
              className="haru-radio"
              name={groupName}
              value={option.value}
              checked={current === option.value}
              disabled={option.disabled}
              aria-describedby={descriptionId}
              onChange={() => select(option.value)}
            />
            <div style={{ display: 'flex', flexDirection: 'column', gap: 1 }}>
              <label htmlFor={id} style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}>
                {option.label}
              </label>
              {option.description ? (
                <span
                  id={descriptionId}
                  style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}
                >
                  {option.description}
                </span>
              ) : null}
            </div>
          </div>
        );
      })}
    </fieldset>
  );
}
