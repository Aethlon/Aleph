import * as React from "react";

export interface ProgressProps extends React.HTMLAttributes<HTMLDivElement> {
  /** 0 to 100. Values outside the range are clamped. */
  value?: number;
}

/**
 * Determinate progress bar.
 *
 * The bar is the accessible object, not decoration: `role="progressbar"` plus
 * the min/max/now trio is what lets a screen reader announce how far a run has
 * got. `aria-label` (or `aria-labelledby`) still comes from the caller, so the
 * same bar can describe an upload, an index build or a plan.
 */
export function Progress({ value = 0, style, ...props }: ProgressProps) {
  const percentage = Math.min(100, Math.max(0, value));

  return (
    <div
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(percentage)}
      style={{
        position: "relative",
        height: "6px",
        width: "100%",
        borderRadius: "var(--radius-pill)",
        background: "var(--overlay-hover)",
        overflow: "hidden",
        border: "1px solid var(--border-subtle)",
        ...style,
      }}
      {...props}
    >
      <div
        style={{
          height: "100%",
          width: `${percentage}%`,
          background: percentage > 85
            ? "var(--error)"
            : percentage > 60
            ? "var(--warning)"
            : "var(--accent)",
          borderRadius: "var(--radius-pill)",
          transition: "width 0.4s cubic-bezier(0.16, 1, 0.3, 1)",
        }}
      />
    </div>
  );
}
