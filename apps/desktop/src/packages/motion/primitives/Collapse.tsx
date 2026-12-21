/**
 * Collapse - height primitive for expandable sections.
 *
 * Animates between `height: 0` and `height: auto` (framer-motion resolves the
 * measured height) with an opacity cross-fade and clipped overflow. Reduced
 * motion keeps the state change and removes the animation.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { scaleTransition, transitions } from '../transitions';
import { collapse } from '../variants';
import { useMotionPreference } from '../preferences';

export interface CollapseProps extends Omit<HTMLMotionProps<'div'>, 'variants'> {
  /** Whether the content is expanded. Defaults to true. */
  show?: boolean;
}

export function Collapse({ show = true, transition, style, ...rest }: CollapseProps) {
  const { reduced, scale } = useMotionPreference();
  return (
    <motion.div
      {...rest}
      style={{ overflow: 'hidden', ...style }}
      initial={false}
      animate={show ? 'visible' : 'hidden'}
      variants={collapse}
      transition={reduced ? { duration: 0 } : scaleTransition(transition ?? transitions.base, scale)}
    />
  );
}

export default Collapse;
