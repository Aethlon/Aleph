/**
 * AnimateHeight - height-only expand/collapse.
 *
 * `Collapse` cross-fades opacity as well; this primitive is for layouts where
 * the content must stay fully opaque (a growing form section, a list that
 * reveals rows). Height animates to the measured `auto` value and overflow is
 * clipped while it moves.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { scaleTransition, transitions } from '../transitions';
import { useMotionPreference } from '../preferences';

export interface AnimateHeightProps extends Omit<HTMLMotionProps<'div'>, 'variants'> {
  /** Whether the content is expanded. Defaults to true. */
  show?: boolean;
}

export function AnimateHeight({ show = true, transition, style, ...rest }: AnimateHeightProps) {
  const { reduced, scale } = useMotionPreference();
  return (
    <motion.div
      {...rest}
      style={{ overflow: 'hidden', ...style }}
      initial={false}
      animate={{ height: show ? 'auto' : 0 }}
      transition={reduced ? { duration: 0 } : scaleTransition(transition ?? transitions.base, scale)}
    />
  );
}

export default AnimateHeight;
