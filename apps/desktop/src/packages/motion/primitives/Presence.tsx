/**
 * Presence - mount/unmount fade built on AnimatePresence.
 *
 * Children own their markup; this wrapper owns the enter/exit fade so callers
 * do not repeat the same variants. Reduced motion keeps the mount/unmount
 * behaviour and removes the animation.
 */
import type { ReactNode } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { scaleTransition, transitions } from '../transitions';
import { fade } from '../variants';
import { useMotionPreference } from '../preferences';

export type PresenceMode = 'sync' | 'wait' | 'popLayout';

export interface PresenceProps {
  /** Whether the child is mounted. */
  show: boolean;
  children: ReactNode;
  /** Forwarded to AnimatePresence. Defaults to `sync`. */
  mode?: PresenceMode;
  className?: string;
}

export function Presence({ show, children, mode = 'sync', className }: PresenceProps) {
  const { reduced, scale } = useMotionPreference();
  return (
    <AnimatePresence mode={mode} initial={false}>
      {show && (
        <motion.div
          key="presence"
          className={className}
          variants={fade}
          initial="hidden"
          animate="visible"
          exit="exit"
          transition={reduced ? { duration: 0 } : scaleTransition(transitions.base, scale)}
        >
          {children}
        </motion.div>
      )}
    </AnimatePresence>
  );
}

export default Presence;
