import { type CSSProperties, type ReactNode } from 'react';

export interface PanelHeaderProps {
  title: string;
  subtitle?: string;
  icon?: ReactNode;
  actions?: ReactNode;
  /** Optional trailing status (a chip or dot). */
  status?: ReactNode;
  style?: CSSProperties;
}

/**
 * Compact header for a docked panel or card body. One hairline belongs to the
 * panel's own edge, not to this header, so nothing is drawn here.
 */
export function PanelHeader({ title, subtitle, icon, actions, status, style }: PanelHeaderProps) {
  return (
    <header
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 8,
        minHeight: 32,
        padding: '4px 8px',
        minWidth: 0,
        ...style,
      }}
    >
      {icon ? (
        <span aria-hidden style={{ display: 'flex', color: 'var(--text-dim)', flex: '0 0 auto' }}>
          {icon}
        </span>
      ) : null}
      <div style={{ display: 'flex', flexDirection: 'column', gap: 0, minWidth: 0, flex: 1 }}>
        <span
          style={{
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-xs)',
            fontWeight: 600,
            color: 'var(--text-main)',
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
          }}
        >
          {title}
        </span>
        {subtitle ? (
          <span
            style={{
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-dim)',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {subtitle}
          </span>
        ) : null}
      </div>
      {status}
      {actions ? <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>{actions}</div> : null}
    </header>
  );
}
