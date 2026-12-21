/**
 * Stagger - container/item pair for staggered entrances.
 *
 * `<Stagger>` drives its `<StaggerItem>` children through the canonical
 * `staggerContainer` / `staggerItem` variants. The delay is the `fast`
 * duration, so a list of a dozen rows still settles well under the budget.
 */
import { motion, type HTMLMotionProps } from 'framer-motion';
import { staggerContainer, staggerItem } from '../variants';
import { useMotionPreference } from '../preferences';

export interface StaggerProps extends Omit<HTMLMotionProps<'div'>, 'variants'> {
  /** Whether the children are shown. Defaults to true. */
  show?: boolean;
}

export function Stagger({ show = true, ...rest }: StaggerProps) {
  const { reduced } = useMotionPreference();
  return (
    <motion.div
      {...rest}
      initial={false}
      animate={show ? 'visible' : 'hidden'}
      variants={reduced ? { hidden: {}, visible: {} } : staggerContainer}
    />
  );
}

export type StaggerItemProps = Omit<HTMLMotionProps<'div'>, 'variants'>;

export function StaggerItem(props: StaggerItemProps) {
  const { reduced } = useMotionPreference();
  return <motion.div {...props} variants={reduced ? { hidden: {}, visible: {} } : staggerItem} />;
}

export default Stagger;
