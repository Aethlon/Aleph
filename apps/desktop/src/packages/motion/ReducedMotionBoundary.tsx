/**
 * ReducedMotionBoundary - force reduced motion for a subtree.
 *
 * Useful for print surfaces, snapshots and tests that need deterministic
 * output regardless of the OS setting. It nests inside `MotionProvider` and
 * only overrides the reduced flag; the speed preference is preserved.
 */
import { useMemo, type ReactNode } from 'react';
import { MotionProvider, useMotionPreference } from './preferences';

export interface ReducedMotionBoundaryProps {
  children: ReactNode;
  /** Set false to opt a subtree back into motion. Defaults to true. */
  reduced?: boolean;
}

export function ReducedMotionBoundary({ children, reduced = true }: ReducedMotionBoundaryProps) {
  const parent = useMotionPreference();
  const speed = useMemo(() => (reduced ? 'none' : parent.speed), [reduced, parent.speed]);
  return (
    <MotionProvider speed={speed} reduced={reduced}>
      {children}
    </MotionProvider>
  );
}

export default ReducedMotionBoundary;
