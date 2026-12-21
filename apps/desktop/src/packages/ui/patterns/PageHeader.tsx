import { type CSSProperties, type ReactNode } from 'react';

export interface PageHeaderProps {
  title: string;
  subtitle?: string;
  eyebrow?: string;
  icon?: ReactNode;
  actions?: ReactNode;
  style?: CSSProperties;
}

/** Borderless page/section heading: optional eyebrow, icon, title and actions. */
export function PageHeader({
  title,
  subtitle,
  eyebrow,
  icon,
  actions,
  style,
}: PageHeaderProps) {
  return (
    <header
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 10,
        padding: '10px 12px 8px',
        flex: '0 0 auto',
        minWidth: 0,
        ...style,
      }}
    >
      {icon ? (
        <span aria-hidden style={{ display: 'flex', color: 'var(--text-dim)', flex: '0 0 auto' }}>
          {icon}
        </span>
      ) : null}
      <span style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0, flex: 1 }}>
        {eyebrow ? (
          <span
            style={{
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-3xs)',
              fontWeight: 600,
              letterSpacing: '0.08em',
              textTransform: 'uppercase',
              color: 'var(--text-dim)',
            }}
          >
            {eyebrow}
          </span>
        ) : null}
        <h2
          style={{
            margin: 0,
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-sm)',
            fontWeight: 600,
            color: 'var(--text-main)',
            letterSpacing: '0.01em',
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
          }}
        >
          {title}
        </h2>
        {subtitle ? (
          <span
            style={{
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-2xs)',
              color: 'var(--text-dim)',
              lineHeight: 1.4,
            }}
          >
            {subtitle}
          </span>
        ) : null}
      </span>
      {actions ? <span style={{ display: 'flex', alignItems: 'center', gap: 6 }}>{actions}</span> : null}
    </header>
  );
}
