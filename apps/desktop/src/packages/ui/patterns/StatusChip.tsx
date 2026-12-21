import { type CSSProperties, type ReactNode } from 'react';

export type StatusTone = 'neutral' | 'accent' | 'info' | 'success' | 'warning' | 'error';

export interface StatusChipProps {
  children: ReactNode;
  tone?: StatusTone;
  /** Show a leading dot in the tone colour. */
  dot?: boolean;
  icon?: ReactNode;
  title?: string;
  style?: CSSProperties;
}

const TONE_FG: Record<StatusTone, string> = {
  neutral: 'var(--text-muted)',
  accent: 'var(--accent)',
  info: 'var(--info)',
  success: 'var(--success)',
  warning: 'var(--warning)',
  error: 'var(--error)',
};

function toneWash(tone: StatusTone): string {
  if (tone === 'neutral') return 'var(--overlay-hover)';
  return `color-mix(in srgb, ${TONE_FG[tone]} 12%, transparent)`;
}

/** Small pill for a status value; colour comes from the semantic tokens. */
export function StatusChip({
  children,
  tone = 'neutral',
  dot = false,
  icon,
  title,
  style,
}: StatusChipProps) {
  return (
    <span
      title={title}
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 4,
        padding: '2px 8px',
        borderRadius: 'var(--radius-pill)',
        fontFamily: 'var(--font-sans)',
        fontSize: 'var(--font-2xs)',
        fontWeight: 400,
        lineHeight: 1.5,
        color: TONE_FG[tone],
        background: toneWash(tone),
        whiteSpace: 'nowrap',
        ...style,
      }}
    >
      {dot ? (
        <span
          aria-hidden
          style={{
            width: 6,
            height: 6,
            borderRadius: 'var(--radius-pill)',
            background: TONE_FG[tone],
            flex: '0 0 auto',
          }}
        />
      ) : null}
      {icon ? (
        <span aria-hidden style={{ display: 'flex' }}>
          {icon}
        </span>
      ) : null}
      {children}
    </span>
  );
}
