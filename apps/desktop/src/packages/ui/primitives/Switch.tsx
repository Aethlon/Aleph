import * as React from 'react';
import { cx } from './_control';

export interface SwitchProps {
  checked: boolean;
  onCheckedChange?: (checked: boolean) => void;
  label?: string;
  disabled?: boolean;
  id?: string;
  className?: string;
  style?: React.CSSProperties;
}

/** Accessible on/off switch: `role="switch"` plus `aria-checked`. */
export const Switch = React.forwardRef<HTMLButtonElement, SwitchProps>(
  ({ checked, onCheckedChange, label, disabled, id, className, style }, ref) => {
    const generated = React.useId();
    const switchId = id ?? generated;
    return (
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, ...style }}>
        <button
          ref={ref}
          id={switchId}
          type="button"
          role="switch"
          aria-checked={checked}
          aria-label={label}
          disabled={disabled}
          className={cx('haru-switch', className)}
          onClick={() => onCheckedChange?.(!checked)}
        >
          <span className="haru-switch-knob" aria-hidden />
        </button>
        {label ? (
          <span
            onClick={() => {
              if (!disabled) onCheckedChange?.(!checked);
            }}
            style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', cursor: disabled ? 'not-allowed' : 'pointer' }}
          >
            {label}
          </span>
        ) : null}
      </div>
    );
  },
);
Switch.displayName = 'Switch';
