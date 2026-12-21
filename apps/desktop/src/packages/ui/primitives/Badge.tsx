import * as React from "react";

export interface BadgeProps extends React.HTMLAttributes<HTMLSpanElement> {
  variant?: "default" | "info" | "success" | "warning" | "error";
}

const variantStyles: Record<
  NonNullable<BadgeProps["variant"]>,
  { color: string; background: string }
> = {
  default: {
    color: "var(--text-muted)",
    background: "var(--bg-hover)",
  },
  info: {
    color: "var(--info)",
    background: "color-mix(in srgb, var(--info) 12%, transparent)",
  },
  success: {
    color: "var(--success)",
    background: "color-mix(in srgb, var(--success) 12%, transparent)",
  },
  warning: {
    color: "var(--warning)",
    background: "color-mix(in srgb, var(--warning) 12%, transparent)",
  },
  error: {
    color: "var(--error)",
    background: "color-mix(in srgb, var(--error) 12%, transparent)",
  },
};

export function Badge({
  children,
  variant = "default",
  style,
  ...props
}: BadgeProps) {
  const v = variantStyles[variant];

  return (
    <span
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: "4px",
        borderRadius: "9999px",
        padding: "2px 8px",
        fontSize: "var(--font-2xs)",
        fontWeight: 400,
        fontFamily: "var(--font-sans)",
        color: v.color,
        background: v.background,
        ...style,
      }}
      {...props}
    >
      {children}
    </span>
  );
}
