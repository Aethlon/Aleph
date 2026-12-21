import { type CSSProperties, type ReactNode } from 'react';

export interface SettingGroupProps {
  title?: string;
  description?: string;
  children: ReactNode;
  actions?: ReactNode;
  style?: CSSProperties;
}

/**
 * A named run of SettingRows. Separation comes from spacing and one hairline
 * between groups, never from a nested bordered card.
 */
export function SettingGroup({ title, description, children, actions, style }: SettingGroupProps) {
  return (
    <section style={{ display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0, ...style }}>
      {title || actions ? (
        <header style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '6px 4px 2px' }}>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 1, flex: 1, minWidth: 0 }}>
            {title ? (
              <h4
                style={{
                  margin: 0,
                  fontFamily: 'var(--font-sans)',
                  fontSize: 'var(--font-3xs)',
                  fontWeight: 600,
                  letterSpacing: '0.07em',
                  textTransform: 'uppercase',
                  color: 'var(--text-dim)',
                }}
              >
                {title}
              </h4>
            ) : null}
            {description ? (
              <span style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
                {description}
              </span>
            ) : null}
          </div>
          {actions}
        </header>
      ) : null}
      <div style={{ display: 'flex', flexDirection: 'column' }}>{children}</div>
    </section>
  );
}
