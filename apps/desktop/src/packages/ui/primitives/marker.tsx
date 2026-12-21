import * as React from "react";
import { cn } from "../../../lib/utils";

export interface MarkerProps extends React.HTMLAttributes<HTMLSpanElement> {
  /** Override the highlight/underline color (defaults to the theme accent). */
  color?: string;
}

/**
 * Text highlight — inline span with a tinted highlight background and an
 * animated underline reveal (draws left-to-right once on mount).
 */
export function Marker({
  children,
  color,
  className,
  style,
  ...props
}: MarkerProps) {
  return (
    <span
      className={cn("marker", className)}
      style={{
        ...(color
          ? {
              backgroundColor: `color-mix(in srgb, ${color} 18%, transparent)`,
              backgroundImage: `linear-gradient(to bottom, transparent calc(100% - 2px), ${color} 2px)`,
            }
          : undefined),
        ...style,
      }}
      {...props}
    >
      {children}
    </span>
  );
}
