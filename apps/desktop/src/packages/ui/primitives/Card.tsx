import * as React from "react";
import { cn } from "../../../lib/utils";

export interface CardProps extends React.HTMLAttributes<HTMLDivElement> {
  title?: string;
  subtitle?: string;
  footer?: React.ReactNode;
}

export function Card({
  className,
  title,
  subtitle,
  children,
  footer,
  style,
  onClick,
  ...props
}: CardProps) {
  return (
    <div
      className={cn("haru-ui-card", className)}
      onClick={onClick}
      style={{
        background: "var(--bg-surface)",
        border: "1px solid var(--border)",
        borderRadius: "8px",
        padding: "16px",
        fontFamily: "var(--font-sans)",
        cursor: onClick ? "pointer" : undefined,
        ...style,
      }}
      {...props}
    >
      {(title || subtitle) && (
        <div
          style={{
            marginBottom: "16px",
          }}
        >
          {title && (
            <h3
              style={{
                fontSize: "var(--font-md)",
                fontWeight: 500,
                color: "var(--text-main)",
                margin: 0,
              }}
            >
              {title}
            </h3>
          )}
          {subtitle && (
            <p
              style={{
                fontSize: "var(--font-2xs)",
                color: "var(--text-muted)",
                margin: "4px 0 0 0",
              }}
            >
              {subtitle}
            </p>
          )}
        </div>
      )}
      <div>{children}</div>
      {footer && (
        <div
          style={{
            marginTop: "16px",
            paddingTop: "12px",
            borderTop: "1px solid var(--border)",
          }}
        >
          {footer}
        </div>
      )}
    </div>
  );
}
