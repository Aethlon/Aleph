/**
 * Fade - opacity primitive that reads the reduced-motion preference.
 *
 * Content stays mounted; `show` drives between the `visible` and `hidden`
 * variant. When the person asked for reduced motion the transition duration
 * drops to zero, so state still changes but nothing animates.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { scaleTransition, transitions } from '../transitions';
import { fade } from '../variants';
import { useMotionPreference } from '../preferences';

export interface FadeProps extends Omit<HTMLMotionProps<'div'>, 'variants'> {
  /** Whether the content is shown. Defaults to true. */
  show?: boolean;
}

export function Fade({ show = true, transition, ...rest }: FadeProps) {
  const { reduced, scale } = useMotionPreference();
  return (
    <motion.div
      {...rest}
      initial={false}
      animate={show ? 'visible' : 'hidden'}
      variants={fade}
      transition={reduced ? { duration: 0 } : scaleTransition(transition ?? transitions.base, scale)}
    />
  );
}

export default Fade;
