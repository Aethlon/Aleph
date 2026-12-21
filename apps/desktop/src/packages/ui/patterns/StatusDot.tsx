import { type CSSProperties } from 'react';
import type { StatusTone } from './StatusChip';
import './patterns.css';

export interface StatusDotProps {
  tone?: StatusTone;
  /** Pulse for a running state (1200ms, per the motion contract). */
  pulse?: boolean;
  label?: string;
  size?: number;
  style?: CSSProperties;
}

const TONE: Record<StatusTone, string> = {
  neutral: 'var(--text-muted)',
  accent: 'var(--accent)',
  info: 'var(--info)',
  success: 'var(--success)',
  warning: 'var(--warning)',
  error: 'var(--error)',
};

/** A single status dot. The label is announced, the dot itself is not. */
export function StatusDot({ tone = 'neutral', pulse = false, label, size = 6, style }: StatusDotProps) {
  return (
    <span
      role={label ? 'status' : undefined}
      aria-label={label}
      title={label}
      className={pulse ? 'haru-status-dot--pulse' : undefined}
      style={{
        display: 'inline-block',
        width: size,
        height: size,
        borderRadius: '9999px',
        background: TONE[tone],
        flex: '0 0 auto',
        ...style,
      }}
    />
  );
}
