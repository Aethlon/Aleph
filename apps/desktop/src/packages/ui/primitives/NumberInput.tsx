import * as React from 'react';
import { MinusIcon, PlusIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { cx } from './_control';

export interface NumberInputProps
  extends Omit<React.InputHTMLAttributes<HTMLInputElement>, 'type' | 'onChange' | 'value'> {
  value: number;
  onValueChange: (value: number) => void;
  min?: number;
  max?: number;
  step?: number;
}

/** Numeric field with explicit stepper buttons and clamped bounds. */
export const NumberInput = React.forwardRef<HTMLInputElement, NumberInputProps>(
  ({ value, onValueChange, min, max, step = 1, className, disabled, ...props }, ref) => {
    const clamp = (next: number) => {
      if (typeof min === 'number' && next < min) return min;
      if (typeof max === 'number' && next > max) return max;
      return next;
    };
    const stepper = (direction: 1 | -1) => (
      <button
        type="button"
        aria-label={direction === 1 ? 'Increase' : 'Decrease'}
        disabled={disabled}
        onClick={() => onValueChange(clamp(value + direction * step))}
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          width: 18,
          height: 18,
          color: 'var(--text-dim)',
          cursor: disabled ? 'not-allowed' : 'pointer',
        }}
      >
        <PhosphorIcon
          icon={direction === 1 ? PlusIcon : MinusIcon}
          size={12}
          strokeWidth={1.8}
          color="currentColor"
        />
      </button>
    );
    return (
      <div className={cx('haru-control', className)}>
        {stepper(-1)}
        <input
          ref={ref}
          type="number"
          className="haru-control-input"
          value={value}
          min={min}
          max={max}
          step={step}
          disabled={disabled}
          aria-valuemin={min}
          aria-valuemax={max}
          aria-valuenow={value}
          onChange={(event) => {
            const next = Number(event.target.value);
            if (!Number.isNaN(next)) onValueChange(clamp(next));
          }}
          {...props}
        />
        {stepper(1)}
      </div>
    );
  },
);
NumberInput.displayName = 'NumberInput';
