import * as React from "react";
import { motion } from "framer-motion";

export interface SpinnerProps {
  size?: "sm" | "md" | "lg";
  /**
   * `dots` is the guide-compliant running indicator. `pulse` is a single
   * breathing dot, used where a 3-dot cascade would be visually noisy.
   * There is deliberately no `ring` variant - the style guide forbids
   * rotating spinners; use the canonical `Loader` from
   * `packages/motion` for any running agent/session/task.
   */
  variant?: "dots" | "pulse";
  style?: React.CSSProperties;
  /** Accessible name; also the announcement text. */
  label?: string;
}

const sizeMap: Record<NonNullable<SpinnerProps["size"]>, number> = {
  sm: 16,
  md: 24,
  lg: 36,
};

const dotCount = 3;

export function Spinner({
  size = "md",
  variant = "dots",
  style,
  label = "Working",
}: SpinnerProps) {
  const px = sizeMap[size];

  if (variant === "pulse") {
    return (
      <motion.span
        role="status"
        aria-label={label}
        animate={{ scale: [1, 0.75, 1], opacity: [0.6, 1, 0.6] }}
        transition={{ repeat: Infinity, duration: 1.2, ease: "easeInOut" }}
        style={{
          display: "block",
          width: px * 0.4,
          height: px * 0.4,
          borderRadius: "50%",
          background: "var(--accent)",
          ...style,
        }}
      />
    );
  }

  const dotSize = Math.max(4, px * 0.15);
  return (
    <div
      role="status"
      aria-label={label}
      style={{
        display: "flex",
        alignItems: "center",
        gap: Math.max(3, px * 0.13),
        ...style,
      }}
    >
      {Array.from({ length: dotCount }).map((_, i) => (
        <motion.span
          key={i}
          aria-hidden="true"
          animate={{ y: [0, -px * 0.25, 0] }}
          transition={{
            repeat: Infinity,
            duration: 1.2,
            delay: i * 0.12,
            ease: "easeInOut",
          }}
          style={{
            display: "block",
            width: dotSize,
            height: dotSize,
            borderRadius: "50%",
            background: "var(--accent)",
          }}
        />
      ))}
    </div>
  );
}
