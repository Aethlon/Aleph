/**
 * Reduced-motion signal for the motion primitives.
 *
 * framer-motion already ships a hook that reads `prefers-reduced-motion` and
 * subscribes to changes, so this module reuses it instead of keeping a second
 * copy of the media-query logic. It normalises framer's `boolean | null` to a
 * plain boolean: a missing media query must never disable an affordance.
 */
import { useReducedMotion as useFramerReducedMotion } from 'framer-motion';

export function useReducedMotion(): boolean {
  return useFramerReducedMotion() ?? false;
}

/** Alias kept for callers that name the media query explicitly. */
export const usePrefersReducedMotion = useReducedMotion;

export default useReducedMotion;
