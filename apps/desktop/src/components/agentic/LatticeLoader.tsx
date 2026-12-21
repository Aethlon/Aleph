/**
 * Compatibility shim: LatticeLoader is now `Loader` (`variant="lattice"`) in
 * `packages/motion`. New code should import `Loader` from there.
 */
export { default, LATTICE_PATTERNS } from '../../packages/motion/primitives/LatticeLoader';
export type { LatticeStatus, LatticeLoaderProps } from '../../packages/motion/primitives/LatticeLoader';
