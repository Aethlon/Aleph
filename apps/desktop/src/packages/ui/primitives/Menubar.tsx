import * as React from 'react';
import { cx } from './_control';

export interface MenubarItem {
  label: string;
  onSelect?: () => void;
  disabled?: boolean;
  danger?: boolean;
}

export interface MenubarMenu {
  label: string;
  items: readonly MenubarItem[];
}

export interface MenubarProps {
  menus: readonly MenubarMenu[];
  label?: string;
  className?: string;
  style?: React.CSSProperties;
}

/** Horizontal application menu bar with one open menu at a time. */
export function Menubar({ menus, label = 'Application menu', className, style }: MenubarProps) {
  const [openIndex, setOpenIndex] = React.useState<number | null>(null);
  const rootRef = React.useRef<HTMLDivElement>(null);

  React.useEffect(() => {
    if (openIndex === null) return;
    const onPointerDown = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpenIndex(null);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setOpenIndex(null);
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [openIndex]);

  return (
    <div
      ref={rootRef}
      role="menubar"
      aria-label={label}
      className={cx(className)}
      style={{ display: 'flex', alignItems: 'center', gap: 2, ...style }}
    >
      {menus.map((menu, index) => (
        <div key={menu.label} style={{ position: 'relative' }}>
          <button
            type="button"
            role="menuitem"
            aria-haspopup="menu"
            aria-expanded={openIndex === index}
            onClick={() => setOpenIndex(openIndex === index ? null : index)}
            style={{
              padding: '3px 8px',
              borderRadius: 'var(--radius-sm)',
              color: 'var(--text-main)',
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-xs)',
              background: openIndex === index ? 'var(--overlay-hover)' : 'transparent',
              cursor: 'pointer',
            }}
          >
            {menu.label}
          </button>
          {openIndex === index ? (
            <div role="menu" className="haru-menu" style={{ position: 'absolute', top: '100%', left: 0, zIndex: 'var(--z-popover)' }}>
              {menu.items.map((item) => (
                <button
                  key={item.label}
                  type="button"
                  role="menuitem"
                  className="haru-menu-item"
                  data-danger={item.danger || undefined}
                  disabled={item.disabled}
                  onClick={() => {
                    if (item.disabled) return;
                    item.onSelect?.();
                    setOpenIndex(null);
                  }}
                >
                  {item.label}
                </button>
              ))}
            </div>
          ) : null}
        </div>
      ))}
    </div>
  );
}
