import { type CSSProperties, type ReactNode } from 'react';

export interface PropertyGroupProps {
  title?: string;
  children: ReactNode;
  actions?: ReactNode;
  style?: CSSProperties;
}

/** A run of PropertyRows with an optional title. No nested card chrome. */
export function PropertyGroup({ title, children, actions, style }: PropertyGroupProps) {
  return (
    <section style={{ display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0, ...style }}>
      {title || actions ? (
        <header style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '4px 2px' }}>
          {title ? (
            <h4 style={{ margin: 0, flex: 1, color: 'var(--text-dim)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-3xs)', fontWeight: 600, letterSpacing: '0.07em', textTransform: 'uppercase' }}>
              {title}
            </h4>
          ) : <span style={{ flex: 1 }} />}
          {actions}
        </header>
      ) : null}
      <div style={{ display: 'flex', flexDirection: 'column' }}>{children}</div>
    </section>
  );
}
