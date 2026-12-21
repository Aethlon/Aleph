import { Loader } from './Loader';

/**
 * Backward-compatible wrapper over `Loader` (`variant="dots"`).
 * New code should import `Loader` from `packages/motion`.
 */
export interface ProgressDotsProps {
  className?: string;
  style?: React.CSSProperties;
  size?: number;
  gap?: number;
}

export function ProgressDots({ size = 4, gap = 3, ...rest }: ProgressDotsProps) {
  return <Loader variant="dots" size={size} gap={gap} {...rest} />;
}

export default ProgressDots;
