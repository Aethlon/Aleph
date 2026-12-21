import * as React from "react";

export function ButtonGroup({ children, style, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      style={{
        display: "flex",
        alignItems: "center",
        gap: "4px",
        ...style,
      }}
      {...props}
    >
      {children}
    </div>
  );
}

export function ButtonGroupText({ children, style, ...props }: React.HTMLAttributes<HTMLSpanElement>) {
  return (
    <span
      style={{
        fontSize: "var(--font-2xs)",
        color: "var(--text-dim)",
        fontFamily: "var(--font-sans)",
        ...style,
      }}
      {...props}
    >
      {children}
    </span>
  );
}
