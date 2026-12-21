import { type CSSProperties, type ReactNode } from 'react';

export interface FilterChip {
  id: string;
  label: string;
  active?: boolean;
  count?: number;
  disabled?: boolean;
}

export interface FilterBarProps {
  filters: readonly FilterChip[];
  onToggle?: (id: string) => void;
  onClear?: () => void;
  /** Search field or scope selector. */
  search?: ReactNode;
  actions?: ReactNode;
  style?: CSSProperties;
}

/** Horizontal filter strip. Active filters are filled with the overlay wash. */
export function FilterBar({ filters, onToggle, onClear, search, actions, style }: FilterBarProps) {
  const anyActive = filters.some((filter) => filter.active);
  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', minWidth: 0, ...style }}>
      {search ? <div style={{ minWidth: 180, flex: '1 1 220px' }}>{search}</div> : null}
      {filters.map((filter) => (
        <button
          key={filter.id}
          type="button"
          aria-pressed={filter.active}
          disabled={filter.disabled}
          onClick={() => onToggle?.(filter.id)}
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            gap: 4,
            height: 24,
            padding: '0 8px',
            borderRadius: 'var(--radius-pill)',
            border: '1px solid',
            borderColor: filter.active ? 'var(--border-accent)' : 'var(--border)',
            background: filter.active ? 'var(--accent-soft)' : 'transparent',
            color: filter.active ? 'var(--text-main)' : 'var(--text-muted)',
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-2xs)',
            cursor: filter.disabled ? 'not-allowed' : 'pointer',
            opacity: filter.disabled ? 0.55 : 1,
          }}
        >
          {filter.label}
          {typeof filter.count === 'number' ? (
            <span style={{ color: 'var(--text-dim)' }}>{filter.count}</span>
          ) : null}
        </button>
      ))}
      {anyActive && onClear ? (
        <button
          type="button"
          onClick={onClear}
          style={{ height: 24, padding: '0 4px', background: 'transparent', border: 0, color: 'var(--text-dim)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)', cursor: 'pointer' }}
        >
          Clear
        </button>
      ) : null}
      {actions ? <div style={{ marginLeft: 'auto', display: 'flex', alignItems: 'center', gap: 6 }}>{actions}</div> : null}
    </div>
  );
}
