import { type CSSProperties, type ReactNode } from 'react';

export interface SettingRowProps {
  label: string;
  description?: string;
  /** The control this row is for (switch, select, button, …). */
  control?: ReactNode;
  icon?: ReactNode;
  /** Associate the label with a form control id. */
  htmlFor?: string;
  style?: CSSProperties;
}

/** One settings line: label + optional description on the left, control right. */
export function SettingRow({
  label,
  description,
  control,
  icon,
  htmlFor,
  style,
}: SettingRowProps) {
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 10,
        padding: '9px 4px',
        minWidth: 0,
        ...style,
      }}
    >
      {icon ? (
        <span
          aria-hidden
          style={{
            display: 'flex',
            alignItems: 'center',
            color: 'var(--text-dim)',
            flex: '0 0 auto',
          }}
        >
          {icon}
        </span>
      ) : null}
      <span style={{ display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0, flex: 1 }}>
        <label
          htmlFor={htmlFor}
          style={{
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-xs)',
            color: 'var(--text-main)',
            cursor: htmlFor ? 'pointer' : undefined,
          }}
        >
          {label}
        </label>
        {description ? (
          <span
            style={{
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-2xs)',
              color: 'var(--text-dim)',
              lineHeight: 1.45,
            }}
          >
            {description}
          </span>
        ) : null}
      </span>
      {control ? <span style={{ display: 'flex', alignItems: 'center', flex: '0 0 auto' }}>{control}</span> : null}
    </div>
  );
}
