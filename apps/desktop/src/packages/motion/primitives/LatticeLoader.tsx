import { Loader, LATTICE_PATTERNS, type LatticeStatus } from './Loader';

export type { LatticeStatus };
export { LATTICE_PATTERNS };

/**
 * Backward-compatible wrapper over `Loader` (`variant="lattice"`).
 * New code should import `Loader` from `packages/motion`.
 */
export interface LatticeLoaderProps {
  status?: LatticeStatus;
  size?: 'xs' | 'sm' | 'md';
  label?: string;
  /** `subagent` uses a distinct violet tone and reversed wave. */
  variant?: 'default' | 'subagent';
}

export default function LatticeLoader({
  status = 'working',
  size = 'sm',
  label,
  variant = 'default',
}: LatticeLoaderProps) {
  return (
    <Loader
      variant="lattice"
      status={status}
      size={size}
      label={label}
      subagent={variant === 'subagent'}
    />
  );
}
