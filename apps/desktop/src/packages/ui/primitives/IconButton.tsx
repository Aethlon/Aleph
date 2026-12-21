import * as React from 'react';
import { Button, type ButtonProps } from './button';

export interface IconButtonProps extends Omit<ButtonProps, 'children' | 'size'> {
  /** Accessible name. Required: an icon-only control must be announced. */
  label: string;
  icon: React.ReactNode;
  size?: 'sm' | 'md' | 'lg';
}

const SIZE: Record<NonNullable<IconButtonProps['size']>, number> = {
  sm: 26,
  md: 32,
  lg: 38,
};

/**
 * Square, icon-only button. Wraps the canonical Button so it inherits the
 * theme recipe, and always carries an `aria-label` plus a matching tooltip.
 */
export const IconButton = React.forwardRef<HTMLButtonElement, IconButtonProps>(
  ({ label, icon, size = 'md', variant = 'ghost', title, style, ...props }, ref) => {
    const edge = SIZE[size];
    return (
      <Button
        ref={ref}
        size="icon"
        variant={variant}
        aria-label={label}
        title={title ?? label}
        {...props}
        style={{ width: edge, height: edge, padding: 0, ...style }}
      >
        <span aria-hidden style={{ display: 'flex' }}>
          {icon}
        </span>
      </Button>
    );
  },
);
IconButton.displayName = 'IconButton';
