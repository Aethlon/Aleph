/**
 * LayoutTransition - animate a layout change with a canonical spring.
 *
 * Use it for a surface that changes size or position in place (a panel that
 * grows, a row that moves). Reduced motion snaps to the new layout.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { springs } from '../springs';
import { useMotionPreference } from '../preferences';

export interface LayoutTransitionProps extends HTMLMotionProps<'div'> {
  /** Spring preset for the layout change. Defaults to `soft`. */
  spring?: keyof typeof springs;
}

export function LayoutTransition({ spring = 'soft', transition, ...rest }: LayoutTransitionProps) {
  const { reduced } = useMotionPreference();
  return (
    <motion.div
      layout
      {...rest}
      transition={reduced ? { duration: 0 } : (transition ?? springs[spring])}
    />
  );
}

export default LayoutTransition;
