import type { CSSProperties } from 'react';
import type { Icon, IconProps, IconWeight } from '@phosphor-icons/react';

/**
 * One adapter for the app's Phosphor icons.
 *
 * The `size` / `strokeWidth` / `color` call-site shape predates the icon-port
 * and is kept because 1,100+ call sites already speak it. The adapter maps
 * `strokeWidth` to a Phosphor weight, passes `mirrored` for the right-hand
 * panel toggle, and turns `filled` into the solid weight used by active
 * toggles and selected navigation items.
 */
export function PhosphorIcon({
  icon: IconComponent,
  size = 16,
  strokeWidth = 1.75,
  color = 'currentColor',
  className,
  filled = false,
  mirrored = false,
  style,
  ...rest
}: {
  icon: Icon;
  size?: number;
  strokeWidth?: number;
  color?: string;
  className?: string;
  /** Toggle/active state: render the solid Phosphor weight. */
  filled?: boolean;
  /** Mirror a directional icon (the right panel is the left panel's mirror). */
  mirrored?: boolean;
  style?: CSSProperties;
  [key: string]: unknown;
}) {
  const weight: IconWeight = filled
    ? 'fill'
    : strokeWidth >= 2
      ? 'bold'
      : strokeWidth <= 1.4
        ? 'light'
        : 'regular';
  return (
    <IconComponent
      size={size}
      color={color}
      weight={weight}
      mirrored={mirrored}
      className={className}
      style={style}
      {...(rest as IconProps)}
    />
  );
}
