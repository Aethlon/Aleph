import { type CSSProperties, type ReactNode } from 'react';

export interface ListItemProps {
  title: ReactNode;
  description?: ReactNode;
  leading?: ReactNode;
  trailing?: ReactNode;
  selected?: boolean;
  disabled?: boolean;
  onClick?: () => void;
  onDoubleClick?: () => void;
  style?: CSSProperties;
}

/** One dense list row. Selection is a wash, never an outline. */
export function ListItem({
  title,
  description,
  leading,
  trailing,
  selected = false,
  disabled = false,
  onClick,
  onDoubleClick,
  style,
}: ListItemProps) {
  const interactive = Boolean(onClick || onDoubleClick);
  return (
    <div
      role={interactive ? 'button' : undefined}
      tabIndex={interactive && !disabled ? 0 : undefined}
      aria-disabled={disabled || undefined}
      aria-pressed={interactive ? selected : undefined}
      onClick={disabled ? undefined : onClick}
      onDoubleClick={disabled ? undefined : onDoubleClick}
      onKeyDown={(event) => {
        if (disabled || !onClick) return;
        if (event.key === 'Enter' || event.key === ' ') {
          event.preventDefault();
          onClick();
        }
      }}
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 8,
        minHeight: 'var(--density-row-h, 2rem)',
        padding: '4px 8px',
        borderRadius: 'var(--row-radius, 0.5rem)',
        background: selected ? 'var(--overlay-active)' : 'transparent',
        color: disabled ? 'var(--text-faint)' : 'var(--text-main)',
        cursor: disabled ? 'not-allowed' : interactive ? 'pointer' : 'default',
        opacity: disabled ? 0.6 : 1,
        ...style,
      }}
      onMouseEnter={(event) => {
        if (!disabled && interactive && !selected) event.currentTarget.style.background = 'var(--overlay-hover)';
      }}
      onMouseLeave={(event) => {
        event.currentTarget.style.background = selected ? 'var(--overlay-active)' : 'transparent';
      }}
    >
      {leading ? <span style={{ display: 'flex', flex: '0 0 auto', color: 'var(--text-dim)' }}>{leading}</span> : null}
      <span style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0, flex: 1 }}>
        <span style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-xs)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          {title}
        </span>
        {description ? (
          <span style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
            {description}
          </span>
        ) : null}
      </span>
      {trailing ? <span style={{ display: 'flex', alignItems: 'center', gap: 6, flex: '0 0 auto' }}>{trailing}</span> : null}
    </div>
  );
}
