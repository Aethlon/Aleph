/**
 * AnimatedIcon - swap an icon with a short enter/exit.
 *
 * Keyed by `stateKey`: when the state changes, the previous icon leaves and
 * the next one enters. `mode="wait"` prevents the two from overlapping in a
 * tight toolbar slot. Reduced motion swaps instantly.
 */
import type { ReactNode } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { DURATION } from '../transitions';
import { useMotionPreference } from '../preferences';

export interface AnimatedIconProps {
  /** Identity of the current icon; a change triggers the swap. */
  stateKey: string;
  children: ReactNode;
  className?: string;
}

export function AnimatedIcon({ stateKey, children, className }: AnimatedIconProps) {
  const { reduced, scale } = useMotionPreference();
  const duration = reduced ? 0 : DURATION.fast * scale;
  return (
    <AnimatePresence mode="wait" initial={false}>
      <motion.span
        key={stateKey}
        className={className}
        initial={{ opacity: 0, scale: 0.9 }}
        animate={{ opacity: 1, scale: 1 }}
        exit={{ opacity: 0, scale: 0.9 }}
        transition={{ duration }}
        style={{ display: 'inline-flex' }}
      >
        {children}
      </motion.span>
    </AnimatePresence>
  );
}

export default AnimatedIcon;
