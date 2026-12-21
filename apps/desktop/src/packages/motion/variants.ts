/**
 * Canonical framer-motion variants.
 *
 * Each preset uses the `hidden` / `visible` / `exit` state names so a parent
 * can drive children with `initial="hidden" animate="visible" exit="exit"`.
 * Transitions come from `transitions.ts`, never from inline numbers.
 */
import type { Variants } from 'framer-motion';
import { DURATION, transitions } from './transitions';

const OFFSET = 8;

/** Plain opacity fade. */
export const fade: Variants = {
  hidden: { opacity: 0 },
  visible: { opacity: 1, transition: transitions.base },
  exit: { opacity: 0, transition: transitions.exit },
};

/** Enter from below, leave back toward the origin. */
export const fadeUp: Variants = {
  hidden: { opacity: 0, y: OFFSET },
  visible: { opacity: 1, y: 0, transition: transitions.base },
  exit: { opacity: 0, y: OFFSET / 2, transition: transitions.exit },
};

/** Enter from above (menus dropping from a trigger). */
export const fadeDown: Variants = {
  hidden: { opacity: 0, y: -OFFSET },
  visible: { opacity: 1, y: 0, transition: transitions.base },
  exit: { opacity: 0, y: -OFFSET / 2, transition: transitions.exit },
};

/** Enter from the right. */
export const slideIn: Variants = {
  hidden: { opacity: 0, x: OFFSET },
  visible: { opacity: 1, x: 0, transition: transitions.base },
  exit: { opacity: 0, x: OFFSET, transition: transitions.exit },
};

/** Enter from the left. */
export const slideOut: Variants = {
  hidden: { opacity: 0, x: -OFFSET },
  visible: { opacity: 1, x: 0, transition: transitions.base },
  exit: { opacity: 0, x: -OFFSET, transition: transitions.exit },
};

/** Dialog and popover scale-in. */
export const scaleIn: Variants = {
  hidden: { opacity: 0, scale: 0.97 },
  visible: { opacity: 1, scale: 1, transition: transitions.base },
  exit: { opacity: 0, scale: 0.98, transition: transitions.exit },
};

/** Height collapse with an opacity cross-fade. */
export const collapse: Variants = {
  hidden: { height: 0, opacity: 0, overflow: 'hidden' },
  visible: { height: 'auto', opacity: 1, overflow: 'hidden', transition: transitions.base },
  exit: { height: 0, opacity: 0, overflow: 'hidden', transition: transitions.exit },
};

/** Parent that staggers its children. */
export const staggerContainer: Variants = {
  hidden: {},
  visible: { transition: { staggerChildren: DURATION.fast } },
};

/** Default child for `staggerContainer`. */
export const staggerItem: Variants = {
  hidden: { opacity: 0, y: 3 },
  visible: { opacity: 1, y: 0, transition: transitions.fast },
};

/** Namespaced access for callers that prefer `variants.fade`. */
export const variants = {
  fade,
  fadeUp,
  fadeDown,
  slideIn,
  slideOut,
  scaleIn,
  collapse,
  staggerContainer,
  staggerItem,
};
