/**
 * Compatibility shim: ProgressDots is now `Loader` (`variant="dots"`) in
 * `packages/motion`. New code should import `Loader` from there.
 */
export { ProgressDots, default } from '../../packages/motion/primitives/ProgressDots';
export type { ProgressDotsProps } from '../../packages/motion/primitives/ProgressDots';
