import { type CSSProperties, type HTMLAttributes, type ReactNode } from 'react';

export interface KbdProps extends HTMLAttributes<HTMLElement> {
  children: ReactNode;
  style?: CSSProperties;
}

/**
 * Keyboard hint. Keeps the existing `.haru-kbd` class contract (mono,
 * uppercase, small) and layers the shared chip background token on top.
 */
export function Kbd({ children, className, style, ...props }: KbdProps) {
  return (
    <kbd
      className={className ? `haru-kbd ${className}` : 'haru-kbd'}
      style={{
        fontFamily: 'var(--font-mono)',
        fontSize: 'var(--font-3xs)',
        textTransform: 'uppercase',
        letterSpacing: '0.04em',
        color: 'var(--text-dim)',
        background: 'var(--kbd-chip-bg)',
        borderRadius: 'var(--radius-sm)',
        padding: '1px 5px',
        lineHeight: 1.5,
        ...style,
      }}
      {...props}
    >
      {children}
    </kbd>
  );
}
