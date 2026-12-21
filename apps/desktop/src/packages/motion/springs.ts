/**
 * Canonical spring presets.
 *
 * Springs are for size, position and layout changes where a fixed duration
 * would feel stiff. Keep them few: a new preset should replace one, not sit
 * beside it.
 */
import type { Transition } from 'framer-motion';

export interface SpringPreset {
  type: 'spring';
  stiffness: number;
  damping: number;
  mass: number;
}

export const SPRING = {
  /** Default UI spring: quick with almost no overshoot. */
  soft: { type: 'spring', stiffness: 260, damping: 30, mass: 0.9 },
  /** Smaller surfaces (popovers, chips) that should settle instantly. */
  snappy: { type: 'spring', stiffness: 420, damping: 34, mass: 0.7 },
  /** Morphing and layout changes. Preserves the historical `springMorph`. */
  morph: { type: 'spring', stiffness: 350, damping: 35, mass: 0.8 },
  /** Deliberate overshoot for attention; never for layout. */
  bouncy: { type: 'spring', stiffness: 300, damping: 18, mass: 0.9 },
} as const satisfies Record<string, SpringPreset>;

export type SpringPresetName = keyof typeof SPRING;

/** Alias so callers can read `springs.soft` as well as `SPRING.soft`. */
export const springs = SPRING;

/** Resolve a named preset as a framer-motion transition. */
export function springTransition(preset: SpringPresetName = 'soft'): Transition {
  return SPRING[preset];
}
