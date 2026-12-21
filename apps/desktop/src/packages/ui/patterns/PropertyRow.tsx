import { type CSSProperties, type ReactNode } from 'react';

export interface PropertyRowProps {
  label: ReactNode;
  value?: ReactNode;
  hint?: string;
  control?: ReactNode;
  style?: CSSProperties;
}

/** One property line: label, optional hint, then a value or control. */
export function PropertyRow({ label, value, hint, control, style }: PropertyRowProps) {
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 10,
        padding: '5px 2px',
        minWidth: 0,
        ...style,
      }}
    >
      <span style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0, flex: 1 }}>
        <span style={{ color: 'var(--text-muted)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)' }}>{label}</span>
        {hint ? (
          <span style={{ color: 'var(--text-faint)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-3xs)' }}>{hint}</span>
        ) : null}
      </span>
      {control ?? (
        <span style={{ color: 'var(--text-main)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-xs)', textAlign: 'right', minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis' }}>
          {value}
        </span>
      )}
    </div>
  );
}
