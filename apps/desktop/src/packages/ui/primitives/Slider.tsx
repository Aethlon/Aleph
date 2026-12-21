import * as React from 'react';
import { cx } from './_control';

export interface SliderProps
  extends Omit<React.InputHTMLAttributes<HTMLInputElement>, 'type' | 'value' | 'onChange'> {
  value: number;
  onValueChange?: (value: number) => void;
  label?: string;
  showValue?: boolean;
}

/** Range input with an optional label and live value readout. */
export const Slider = React.forwardRef<HTMLInputElement, SliderProps>(
  ({ value, onValueChange, label, showValue = false, id, className, ...props }, ref) => {
    const generated = React.useId();
    const sliderId = id ?? generated;
    return (
      <div style={{ display: 'flex', flexDirection: 'column', gap: 4, width: '100%' }}>
        {label || showValue ? (
          <div style={{ display: 'flex', justifyContent: 'space-between', gap: 8 }}>
            {label ? (
              <label htmlFor={sliderId} style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)' }}>
                {label}
              </label>
            ) : <span />}
            {showValue ? (
              <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>{value}</span>
            ) : null}
          </div>
        ) : null}
        <input
          ref={ref}
          id={sliderId}
          type="range"
          className={cx('haru-slider', className)}
          value={value}
          onChange={(event) => onValueChange?.(Number(event.target.value))}
          {...props}
        />
      </div>
    );
  },
);
Slider.displayName = 'Slider';
