import { cn } from '../../lib/utils';

/**
 * HARU shimmer - a soft animated placeholder used for agent "thinking"
 * states instead of a spinner or dots. Pure CSS keyframes; respects
 * `prefers-reduced-motion` (see .haru-shimmer in workspace.css).
 */
export function ShimmerLine({
  className,
  style,
  width = '100%',
  height = 10,
}: {
  className?: string;
  style?: React.CSSProperties;
  width?: number | string;
  height?: number | string;
}) {
  return (
    <span
      className={cn('haru-shimmer', className)}
      style={{ width, height, borderRadius: 'var(--radius-sm)', display: 'inline-block', ...style }}
      aria-hidden="true"
    />
  );
}

/**
 * "Thinking…" placeholder: label + staggered shimmer lines. Used in the
 * chat empty state, typing indicator, and live reasoning header.
 */
export default function ThinkingShimmer({
  label = 'thinking',
  lines = 2,
  compact = false,
  className,
  style,
}: {
  label?: string;
  lines?: number;
  compact?: boolean;
  className?: string;
  style?: React.CSSProperties;
}) {
  return (
    <div
      className={cn('haru-thinking-shimmer', className)}
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: compact ? 6 : 8,
        padding: compact ? 0 : '2px 0',
        width: '100%',
        maxWidth: 440,
        ...style,
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <span
          style={{
            fontSize: 'var(--font-2xs)',
            fontFamily: 'var(--font-mono, monospace)',
            color: 'var(--text-dim)',
            letterSpacing: '0.08em',
            textTransform: 'uppercase',
            opacity: 0.85,
          }}
        >
          {label}
        </span>
        <ShimmerLine width={42} height={5} style={{ opacity: 0.6 }} />
      </div>
      {Array.from({ length: lines }).map((_, i) => (
        <ShimmerLine
          key={i}
          width={`${92 - i * 20}%`}
          height={compact ? 8 : 10}
          style={{ opacity: 1 - i * 0.18 }}
        />
      ))}
    </div>
  );
}
