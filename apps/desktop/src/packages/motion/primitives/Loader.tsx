import '../styles/loader.css';
import type { CSSProperties } from 'react';
import { DURATION } from '../transitions';
import { useMotionPreference } from '../preferences';

/**
 * Loader - the canonical loading primitive.
 *
 * Three variants share one preference-aware shell:
 * - `dots`     three pulsing dots (running agent/session/task)
 * - `lattice`  the 7x7 micro-LED status matrix
 * - `progress` a determinate or indeterminate bar
 *
 * Reduced motion stops the animation (the state stays visible) and the
 * motion-speed preference scales the animation through
 * `--loader-motion-scale`.
 */
export type LoaderVariant = 'dots' | 'lattice' | 'progress';
export type LoaderSize = 'xs' | 'sm' | 'md' | 'lg';
export type LoaderTone = 'accent' | 'muted' | 'success' | 'warning' | 'error' | 'neutral';
export type LatticeStatus = 'working' | 'starting' | 'warning' | 'success' | 'failed' | 'idle';
export type LatticeSize = 'xs' | 'sm' | 'md';

/**
 * 7x7 micro-LED matrix intensities per status:
 * 0 = dim base node, 1 = glowing node, 2 = bright focal node.
 */
export const LATTICE_PATTERNS: Record<LatticeStatus, readonly number[]> = {
  // Orbiting geometric core + harmonic perimeter lattice
  working: [
    1, 0, 1, 1, 1, 0, 1,
    0, 1, 0, 1, 0, 1, 0,
    1, 0, 2, 1, 2, 0, 1,
    1, 1, 1, 2, 1, 1, 1,
    1, 0, 2, 1, 2, 0, 1,
    0, 1, 0, 1, 0, 1, 0,
    1, 0, 1, 1, 1, 0, 1,
  ],
  // Upward harmonic chevrons for startup / handshake
  starting: [
    0, 0, 0, 2, 0, 0, 0,
    0, 0, 1, 2, 1, 0, 0,
    0, 1, 0, 1, 0, 1, 0,
    1, 0, 1, 2, 1, 0, 1,
    0, 1, 0, 1, 0, 1, 0,
    1, 0, 0, 1, 0, 0, 1,
    0, 0, 1, 0, 1, 0, 0,
  ],
  // Crisp amber warning triangle + exclamation core
  warning: [
    0, 0, 0, 2, 0, 0, 0,
    0, 0, 1, 2, 1, 0, 0,
    0, 1, 0, 2, 0, 1, 0,
    0, 1, 0, 2, 0, 1, 0,
    1, 0, 0, 0, 0, 0, 1,
    1, 0, 0, 2, 0, 0, 1,
    1, 1, 1, 1, 1, 1, 1,
  ],
  // Crisp checkmark inside a soft corner-lit halo
  success: [
    0, 0, 0, 0, 0, 0, 1,
    0, 0, 0, 0, 0, 2, 1,
    0, 0, 0, 0, 2, 1, 0,
    1, 0, 0, 2, 1, 0, 0,
    2, 1, 2, 1, 0, 0, 0,
    0, 2, 1, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0,
  ],
  // Crisp 7x7 crimson X alert mark
  failed: [
    2, 1, 0, 0, 0, 1, 2,
    1, 2, 1, 0, 1, 2, 1,
    0, 1, 2, 1, 2, 1, 0,
    0, 0, 1, 2, 1, 0, 0,
    0, 1, 2, 1, 2, 1, 0,
    1, 2, 1, 0, 1, 2, 1,
    2, 1, 0, 0, 0, 1, 2,
  ],
  // Quiet dim dot matrix at rest
  idle: [
    0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 1, 0, 0, 0,
    0, 0, 1, 1, 1, 0, 0,
    0, 1, 1, 2, 1, 1, 0,
    0, 0, 1, 1, 1, 0, 0,
    0, 0, 0, 1, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0,
  ],
};

function cellPhaseOrder(index: number, status: LatticeStatus): number {
  const row = Math.floor(index / 7);
  const col = index % 7;
  if (status === 'starting') return 6 - row + Math.abs(col - 3) * 0.5;
  if (status === 'success') return col + (6 - row) * 0.3;
  if (status === 'failed' || status === 'warning') {
    return Math.abs(row - 3) + Math.abs(col - 3);
  }
  // Radial + spiral harmonic wave across the 7x7 matrix
  const dist = Math.hypot(row - 3, col - 3);
  const swirl = (row + col) * 0.28;
  return Number((dist + swirl).toFixed(2));
}

const TONE_COLOR: Record<LoaderTone, string> = {
  accent: 'var(--accent)',
  muted: 'var(--text-dim)',
  success: 'var(--success)',
  warning: 'var(--warning)',
  error: 'var(--error)',
  neutral: 'var(--text-muted)',
};

const DOT_SIZE: Record<LoaderSize, number> = { xs: 3, sm: 4, md: 5, lg: 6 };
const LATTICE_SIZE: Record<LoaderSize, LatticeSize> = { xs: 'xs', sm: 'sm', md: 'md', lg: 'md' };

function toneForStatus(status: LatticeStatus | undefined): LoaderTone | undefined {
  switch (status) {
    case 'failed':
      return 'error';
    case 'warning':
      return 'warning';
    case 'success':
      return 'success';
    case 'idle':
      return 'muted';
    case 'working':
    case 'starting':
      return 'accent';
    default:
      return undefined;
  }
}

function sizeToken(size: LoaderSize | number): LoaderSize {
  return typeof size === 'number' ? 'sm' : size;
}

export interface LoaderProps {
  /** Which loading treatment to render. Defaults to `dots`. */
  variant?: LoaderVariant;
  /** Token size, or a dot diameter in pixels for the `dots` variant. */
  size?: LoaderSize | number;
  /** Explicit tone; defaults from `status` (or `accent` for dots/progress). */
  tone?: LoaderTone;
  /** Status for the lattice variant and for error/warning tones elsewhere. */
  status?: LatticeStatus;
  /** Accessible label. Dots default to "Working". */
  label?: string;
  /** Dot gap in pixels. Defaults to 3. */
  gap?: number;
  /** Progress value 0..1; omit for indeterminate. */
  value?: number;
  /** Lattice sub-agent tone (violet, reversed wave). */
  subagent?: boolean;
  className?: string;
  style?: CSSProperties;
}

export function Loader({
  variant = 'dots',
  size = 'sm',
  tone,
  status,
  label,
  gap = 3,
  value,
  subagent = false,
  className,
  style,
}: LoaderProps) {
  const { reduced, scale } = useMotionPreference();
  const motionScale = reduced ? 1 : scale;
  const sharedStyle = { '--loader-motion-scale': motionScale, ...style } as CSSProperties;
  const rootClass = className ? `haru-loader ${className}` : 'haru-loader';

  if (variant === 'lattice') {
    const latticeStatus = status ?? 'working';
    const pattern = LATTICE_PATTERNS[latticeStatus] ?? LATTICE_PATTERNS.working;
    const explicitTone = tone ? TONE_COLOR[tone] : undefined;
    return (
      <span
        className={`${rootClass} haru-lattice`}
        data-reduced={reduced || undefined}
        data-tone={tone}
        data-status={latticeStatus}
        data-size={LATTICE_SIZE[sizeToken(size)]}
        data-variant={subagent ? 'subagent' : undefined}
        role={label ? 'img' : undefined}
        aria-label={label}
        aria-hidden={label ? undefined : true}
        style={explicitTone ? ({ ...sharedStyle, '--lattice-tone': explicitTone } as CSSProperties) : sharedStyle}
      >
        {pattern.map((intensity, idx) => (
          <span
            key={idx}
            className="haru-lattice-cell"
            data-active={intensity > 0 ? String(intensity) : undefined}
            style={{ '--cell-order': cellPhaseOrder(idx, latticeStatus) } as CSSProperties}
          />
        ))}
      </span>
    );
  }

  if (variant === 'progress') {
    const numericValue = typeof value === 'number' && Number.isFinite(value) ? value : undefined;
    const determinate = numericValue !== undefined;
    const percent = numericValue === undefined ? undefined : Math.max(0, Math.min(1, numericValue)) * 100;
    const resolvedTone = tone ?? toneForStatus(status) ?? 'accent';
    return (
      <span
        className={`${rootClass} haru-loader-progress`}
        data-size={sizeToken(size)}
        data-tone={resolvedTone}
        data-reduced={reduced || undefined}
        role="progressbar"
        aria-label={label ?? 'Loading'}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent === undefined ? undefined : Math.round(percent)}
        style={{ color: TONE_COLOR[resolvedTone], ...sharedStyle }}
      >
        <span
          className="haru-loader-progress-fill"
          data-indeterminate={determinate ? undefined : 'true'}
          style={{
            width: percent === undefined ? undefined : `${percent}%`,
            transitionDuration: reduced ? '0ms' : `${DURATION.slow * scale * 1000}ms`,
          }}
        />
      </span>
    );
  }

  const dotSize = typeof size === 'number' ? size : DOT_SIZE[size];
  const resolvedTone = tone ?? toneForStatus(status) ?? 'accent';
  return (
    <span
      className={`${rootClass} haru-progress-dots`}
      data-tone={resolvedTone}
      data-reduced={reduced || undefined}
      style={{ gap, color: TONE_COLOR[resolvedTone], ...sharedStyle }}
      aria-label={label ?? 'Working'}
      role="status"
    >
      <i style={{ width: dotSize, height: dotSize }} />
      <i style={{ width: dotSize, height: dotSize }} />
      <i style={{ width: dotSize, height: dotSize }} />
    </span>
  );
}

export default Loader;
