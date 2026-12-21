/**
 * SharedIndicator - one element that travels between positions.
 *
 * Give sibling indicators the same `layoutId`; framer-motion moves the single
 * shared element to the active sibling instead of cross-fading two. Used for
 * active dots, tab underlines and selection markers.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { springs } from '../springs';
import { useMotionPreference } from '../preferences';

export interface SharedIndicatorProps extends HTMLMotionProps<'span'> {
  /** Identity shared by the indicator's possible positions. */
  id: string;
  /** Spring preset for the travel. Defaults to `snappy`. */
  spring?: keyof typeof springs;
}

export function SharedIndicator({ id, spring = 'snappy', transition, ...rest }: SharedIndicatorProps) {
  const { reduced } = useMotionPreference();
  return (
    <motion.span
      layoutId={id}
      {...rest}
      transition={reduced ? { duration: 0 } : (transition ?? springs[spring])}
    />
  );
}

export default SharedIndicator;
