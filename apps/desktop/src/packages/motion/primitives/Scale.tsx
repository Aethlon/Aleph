/**
 * Scale - dialog/popover scale-in primitive.
 *
 * Enters from `from` (default 0.97) with a fade, settles at 1, and leaves
 * slightly smaller so dismissal reads as "away". Reduced motion keeps the
 * state change and drops the transition.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { scaleTransition, transitions } from '../transitions';
import { useMotionPreference } from '../preferences';

export interface ScaleProps extends Omit<HTMLMotionProps<'div'>, 'variants'> {
  /** Whether the content is shown. Defaults to true. */
  show?: boolean;
  /** Scale the content enters from. Defaults to 0.97. */
  from?: number;
}

export function Scale({ show = true, from = 0.97, transition, ...rest }: ScaleProps) {
  const { reduced, scale } = useMotionPreference();
  return (
    <motion.div
      {...rest}
      initial={false}
      animate={show ? 'visible' : 'hidden'}
      variants={{
        hidden: { opacity: 0, scale: from },
        visible: { opacity: 1, scale: 1 },
        exit: { opacity: 0, scale: from },
      }}
      transition={reduced ? { duration: 0 } : scaleTransition(transition ?? transitions.base, scale)}
    />
  );
}

export default Scale;
