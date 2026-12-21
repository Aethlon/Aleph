/**
 * Slide - directional offset primitive.
 *
 * `direction` is where the content enters *from*: `up` starts below and rises
 * into place. The offset scales with `distance` so dense chrome can use a few
 * pixels and a panel can use more. Reduced motion drops the transition.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { scaleTransition, transitions } from '../transitions';
import { useMotionPreference } from '../preferences';

export type SlideDirection = 'up' | 'down' | 'left' | 'right';

export interface SlideProps extends Omit<HTMLMotionProps<'div'>, 'variants'> {
  /** Whether the content is shown. Defaults to true. */
  show?: boolean;
  /** Side the content enters from. Defaults to `up`. */
  direction?: SlideDirection;
  /** Enter offset in pixels. Defaults to 8. */
  distance?: number;
}

function offsetFor(direction: SlideDirection, distance: number) {
  switch (direction) {
    case 'up':
      return { y: distance };
    case 'down':
      return { y: -distance };
    case 'left':
      return { x: distance };
    case 'right':
      return { x: -distance };
  }
}

export function Slide({
  show = true,
  direction = 'up',
  distance = 8,
  transition,
  ...rest
}: SlideProps) {
  const { reduced, scale } = useMotionPreference();
  return (
    <motion.div
      {...rest}
      initial={false}
      animate={show ? 'visible' : 'hidden'}
      variants={{
        hidden: { opacity: 0, ...offsetFor(direction, distance) },
        visible: { opacity: 1, x: 0, y: 0 },
        exit: { opacity: 0, ...offsetFor(direction, distance) },
      }}
      transition={reduced ? { duration: 0 } : scaleTransition(transition ?? transitions.base, scale)}
    />
  );
}

export default Slide;
