import * as React from 'react';
import { Button, type ButtonProps } from './button';

export interface ToggleButtonProps extends Omit<ButtonProps, 'onChange'> {
  pressed: boolean;
  onPressedChange?: (pressed: boolean) => void;
}

/** A button that keeps state: `aria-pressed` is the contract, not a class. */
export const ToggleButton = React.forwardRef<HTMLButtonElement, ToggleButtonProps>(
  ({ pressed, onPressedChange, variant = 'ghost', onClick, ...props }, ref) => (
    <Button
      ref={ref}
      variant={pressed ? 'secondary' : variant}
      aria-pressed={pressed}
      onClick={(event) => {
        onClick?.(event);
        if (!event.defaultPrevented) onPressedChange?.(!pressed);
      }}
      {...props}
    />
  ),
);
ToggleButton.displayName = 'ToggleButton';
