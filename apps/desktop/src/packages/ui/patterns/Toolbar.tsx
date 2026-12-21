import { type CSSProperties, type ReactNode } from 'react';

export type ToolbarAlign = 'start' | 'center' | 'end' | 'between';

export interface ToolbarProps {
  children: ReactNode;
  align?: ToolbarAlign;
  /** Stick to the top of a scrolling body (uses the z-index scale). */
  sticky?: boolean;
  /** Accessible name for the toolbar. */
  label?: string;
  style?: CSSProperties;
}

const JUSTIFY: Record<ToolbarAlign, CSSProperties['justifyContent']> = {
  start: 'flex-start',
  center: 'center',
  end: 'flex-end',
  between: 'space-between',
};

/** Dense horizontal control strip. Flat, hairline-free; actions only. */
export function Toolbar({
  children,
  align = 'start',
  sticky = false,
  label,
  style,
}: ToolbarProps) {
  return (
    <div
      role="toolbar"
      aria-label={label}
      style={{
        display: 'flex',
        alignItems: 'center',
        justifyContent: JUSTIFY[align],
        gap: 6,
        minHeight: 30,
        padding: '2px 4px',
        position: sticky ? 'sticky' : undefined,
        top: sticky ? 0 : undefined,
        zIndex: sticky ? 'var(--z-sticky)' : undefined,
        background: sticky ? 'var(--bg-surface)' : undefined,
        ...style,
      }}
    >
      {children}
    </div>
  );
}
