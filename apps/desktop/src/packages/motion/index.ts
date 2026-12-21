/**
 * HARU shared motion system.
 *
 * One canonical set of durations, easings, springs, variants and primitives.
 * Import from this barrel (`packages/motion`) rather than re-declaring a
 * local easing array in a component.
 */
export { DURATION, EASE, INDICATOR, tween, transitions, scaleTransition } from './transitions';
export type { Bezier, MotionDuration, MotionEase } from './transitions';

export { SPRING, springs, springTransition } from './springs';
export type { SpringPreset, SpringPresetName } from './springs';

export {
  fade,
  fadeUp,
  fadeDown,
  slideIn,
  slideOut,
  scaleIn,
  collapse,
  staggerContainer,
  staggerItem,
  variants,
} from './variants';

export { useReducedMotion, usePrefersReducedMotion } from './useReducedMotion';

export {
  MotionProvider,
  useMotionPreference,
  useMotionSpeed,
  useMotionScale,
} from './preferences';
export type { MotionPreference, MotionProviderProps, MotionSpeed } from './preferences';

export { ReducedMotionBoundary } from './ReducedMotionBoundary';
export type { ReducedMotionBoundaryProps } from './ReducedMotionBoundary';

export { Fade } from './primitives/Fade';
export type { FadeProps } from './primitives/Fade';
export { Collapse } from './primitives/Collapse';
export type { CollapseProps } from './primitives/Collapse';
export { Slide } from './primitives/Slide';
export type { SlideDirection, SlideProps } from './primitives/Slide';
export { Presence } from './primitives/Presence';
export type { PresenceMode, PresenceProps } from './primitives/Presence';

export { Scale } from './primitives/Scale';
export type { ScaleProps } from './primitives/Scale';
export { AnimateHeight } from './primitives/AnimateHeight';
export type { AnimateHeightProps } from './primitives/AnimateHeight';
export { LayoutTransition } from './primitives/LayoutTransition';
export type { LayoutTransitionProps } from './primitives/LayoutTransition';
export { SharedIndicator } from './primitives/SharedIndicator';
export type { SharedIndicatorProps } from './primitives/SharedIndicator';
export { Stagger, StaggerItem } from './primitives/Stagger';
export type { StaggerItemProps, StaggerProps } from './primitives/Stagger';
export { AnimatedNumber } from './primitives/AnimatedNumber';
export type { AnimatedNumberProps } from './primitives/AnimatedNumber';
export { AnimatedIcon } from './primitives/AnimatedIcon';
export type { AnimatedIconProps } from './primitives/AnimatedIcon';
export { AnimatedCursor } from './primitives/AnimatedCursor';
export type { AnimatedCursorProps } from './primitives/AnimatedCursor';
export { CursorTrail } from './primitives/CursorTrail';
export type { CursorTrailProps } from './primitives/CursorTrail';
export { SelectionHighlight } from './primitives/SelectionHighlight';
export type { SelectionHighlightProps, SelectionRect } from './primitives/SelectionHighlight';
export { Loader } from './primitives/Loader';
export type { LoaderProps, LoaderSize, LoaderTone, LoaderVariant } from './primitives/Loader';
export { ProgressDots } from './primitives/ProgressDots';
export type { ProgressDotsProps } from './primitives/ProgressDots';
export { default as LatticeLoader, LATTICE_PATTERNS } from './primitives/LatticeLoader';
export type { LatticeLoaderProps, LatticeStatus } from './primitives/LatticeLoader';

export { MOTION_REGISTRY, motionRegistryEntry } from './registry';
export type { MotionRegistryEntry, MotionStatus } from './registry';
