/**
 * Canonical durations and easings for HARU motion.
 *
 * The style guide caps content transitions at 240ms and asks for
 * `[0.16, 1, 0.3, 1]` as the standard easing, so every value here is a
 * deliberate budget rather than a per-component guess. Anything longer belongs
 * to a bespoke illustration, not UI motion.
 */
import type { Transition } from 'framer-motion';

/** A cubic-bezier control-point tuple accepted by framer-motion. */
export type Bezier = [number, number, number, number];

/** Durations in seconds. `slow` is the 240ms ceiling from the style guide. */
export const DURATION = {
  /** 120ms - hover, press and other micro-interactions. */
  fast: 0.12,
  /** 180ms - the default for small surfaces and rows. */
  base: 0.18,
  /** 240ms - the largest allowed content transition. */
  slow: 0.24,
} as const;

export type MotionDuration = keyof typeof DURATION;

/**
 * Indicator timings that are deliberately outside the content budget.
 * A running indicator pulses at 1200ms (style guide §14); it is a status
 * signal, not a content transition.
 */
export const INDICATOR = {
  /** 1200ms - the running-agent pulse. */
  pulse: 1.2,
} as const;

/**
 * Canonical easings.
 * - `standard` is HARU's content easing (`[0.16, 1, 0.3, 1]`).
 * - `snappy` is the shorter in/out curve for overlays and controls.
 * - `exit` accelerates away so dismissals feel immediate.
 */
export const EASE: Record<'standard' | 'snappy' | 'exit', Bezier> = {
  standard: [0.16, 1, 0.3, 1],
  snappy: [0.4, 0, 0.2, 1],
  exit: [0.4, 0, 1, 1],
};

export type MotionEase = keyof typeof EASE;

/** Build a tween transition from the canonical scale. */
export function tween(
  duration: number = DURATION.base,
  ease: Bezier = EASE.standard,
): Transition {
  return { type: 'tween', duration, ease };
}

/**
 * Apply the global motion-speed multiplier to a transition.
 *
 * `scale === 0` means motion is off, so the transition collapses to an
 * instant state change. Springs have no duration, so they pass through
 * unchanged (reduced motion is handled by the caller replacing them).
 */
export function scaleTransition(transition: Transition, scale: number): Transition {
  if (scale <= 0) return { duration: 0 };
  if (scale === 1) return transition;
  const duration = (transition as { duration?: number }).duration;
  if (duration === undefined) return transition;
  return { ...transition, duration: duration * scale };
}

/** Ready-to-use named transitions. */
export const transitions = {
  fast: tween(DURATION.fast),
  base: tween(DURATION.base),
  slow: tween(DURATION.slow),
  enter: tween(DURATION.base, EASE.standard),
  exit: tween(DURATION.fast, EASE.exit),
  hover: tween(DURATION.fast, EASE.snappy),
  tap: tween(DURATION.fast, EASE.snappy),
  snappy: tween(DURATION.base, EASE.snappy),
} as const satisfies Record<string, Transition>;
