import { type CSSProperties, type ReactNode } from 'react';

export interface ActionBarProps {
  children: ReactNode;
  /** Primary action, rendered at the end. */
  primary?: ReactNode;
  /** Secondary action, rendered before the primary. */
  secondary?: ReactNode;
  align?: 'start' | 'between';
  sticky?: boolean;
  style?: CSSProperties;
}

/** Persistent action strip for a form or a review surface. */
export function ActionBar({ children, primary, secondary, align = 'between', sticky = false, style }: ActionBarProps) {
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        justifyContent: align === 'between' ? 'space-between' : 'flex-start',
        gap: 8,
        padding: '8px 4px',
        position: sticky ? 'sticky' : undefined,
        bottom: sticky ? 0 : undefined,
        background: sticky ? 'var(--bg-surface)' : undefined,
        zIndex: sticky ? 'var(--z-sticky)' : undefined,
        ...style,
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0, flexWrap: 'wrap' }}>{children}</div>
      {primary || secondary ? (
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flex: '0 0 auto' }}>
          {secondary}
          {primary}
        </div>
      ) : null}
    </div>
  );
}
