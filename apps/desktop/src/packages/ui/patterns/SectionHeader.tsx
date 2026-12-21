import { type CSSProperties, type ReactNode } from 'react';

export interface SectionHeaderProps {
  title: string;
  description?: string;
  actions?: ReactNode;
  eyebrow?: string;
  style?: CSSProperties;
}

/** Section-level heading inside a page body. Quieter than PageHeader. */
export function SectionHeader({ title, description, actions, eyebrow, style }: SectionHeaderProps) {
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'flex-start',
        gap: 10,
        padding: '8px 2px',
        minWidth: 0,
        ...style,
      }}
    >
      <div style={{ display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0, flex: 1 }}>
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
        <h3
          style={{
            margin: 0,
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-xs)',
            fontWeight: 600,
            color: 'var(--text-main)',
            letterSpacing: '0.01em',
          }}
        >
          {title}
        </h3>
        {description ? (
          <span style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', lineHeight: 1.45 }}>
            {description}
          </span>
        ) : null}
      </div>
      {actions ? <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>{actions}</div> : null}
    </div>
  );
}
