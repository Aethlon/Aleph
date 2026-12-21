import { useEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../lib/utils';
import { Kbd } from '../patterns/Kbd';

export interface ContextMenuPoint {
  x: number;
  y: number;
}

export interface ContextMenuItem {
  id: string;
  label: string;
  icon?: ReactNode;
  shortcut?: string;
  danger?: boolean;
  disabled?: boolean;
  /** Draw a hairline above this item. */
  separatorBefore?: boolean;
  onSelect: () => void;
}

export interface ContextMenuProps {
  open: boolean;
  point: ContextMenuPoint | null;
  items: ContextMenuItem[];
  onClose: () => void;
  label?: string;
}

const FOCUSABLE = 'button[role="menuitem"]:not([disabled])';

/**
 * Small shared context menu. It is the right-click/keyboard counterpart to the
 * existing DropdownMenu primitive: fixed to the pointer, portalled so a
 * scrolling rail cannot clip it, and keyboard-operable (arrows, Home/End,
 * Escape). Focus returns to the element that opened it.
 */
export function ContextMenu({
  open,
  point,
  items,
  onClose,
  label = 'Context menu',
}: ContextMenuProps) {
  const menuRef = useRef<HTMLDivElement>(null);
  const previousFocus = useRef<HTMLElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    previousFocus.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const raf = window.requestAnimationFrame(() => {
      menuRef.current?.querySelector<HTMLElement>(FOCUSABLE)?.focus();
    });

    const onPointerDown = (event: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(event.target as Node)) {
        onCloseRef.current();
      }
    };
    const onEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        onCloseRef.current();
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onEscape, true);
    return () => {
      window.cancelAnimationFrame(raf);
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onEscape, true);
      const target = previousFocus.current;
      if (target && document.contains(target)) target.focus();
    };
  }, [open]);

  if (!open || !point) return null;

  const width = 220;
  const estimatedHeight = Math.min(320, items.length * 38 + 14);
  const left = Math.max(8, Math.min(point.x, window.innerWidth - width - 8));
  const top = Math.max(8, Math.min(point.y, window.innerHeight - estimatedHeight - 8));

  const moveFocus = (direction: 1 | -1 | 'first' | 'last') => {
    const nodes = Array.from(
      menuRef.current?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? [],
    );
    if (nodes.length === 0) return;
    const index = nodes.findIndex((node) => node === document.activeElement);
    let next = index;
    if (direction === 'first') next = 0;
    else if (direction === 'last') next = nodes.length - 1;
    else if (direction === 1) next = index < 0 ? 0 : (index + 1) % nodes.length;
    else next = index <= 0 ? nodes.length - 1 : index - 1;
    nodes[next]?.focus();
  };

  return createPortal(
    <div
      ref={menuRef}
      role="menu"
      aria-label={label}
      className="haru-ui-context-menu"
      style={{
        position: 'fixed',
        top,
        left,
        zIndex: 1200,
        minWidth: width,
        padding: 5,
        borderRadius: "var(--radius-md, 10px)",
        border: '1px solid var(--border-strong, var(--border))',
        background: 'var(--bg-panel)',
        boxShadow: 'var(--elevation-modal), var(--dock-ring)',
        fontFamily: 'var(--font-sans)',
      }}
      onKeyDown={(event) => {
        if (event.key === 'ArrowDown') {
          event.preventDefault();
          moveFocus(1);
        } else if (event.key === 'ArrowUp') {
          event.preventDefault();
          moveFocus(-1);
        } else if (event.key === 'Home') {
          event.preventDefault();
          moveFocus('first');
        } else if (event.key === 'End') {
          event.preventDefault();
          moveFocus('last');
        } else if (event.key === 'Tab') {
          event.preventDefault();
          onClose();
        }
      }}
    >
      {items.map((item) => (
        <div key={item.id}>
          {item.separatorBefore && (
            <div
              aria-hidden="true"
              style={{
                height: 1,
                margin: '4px 8px',
                background: 'var(--border)',
              }}
            />
          )}
          <button
            type="button"
            role="menuitem"
            disabled={item.disabled}
            className={cn('haru-ui-context-menu-item', item.danger && 'is-danger')}
            onClick={() => {
              onClose();
              item.onSelect();
            }}
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 9,
              width: '100%',
              minHeight: 32,
              padding: '7px 10px',
              border: 0,
              borderRadius: 7,
              background: 'transparent',
              color: item.danger ? 'var(--error)' : 'var(--text-main)',
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-xs)',
              textAlign: 'left',
              cursor: item.disabled ? 'default' : 'pointer',
              opacity: item.disabled ? 0.45 : 1,
              outline: 'none',
            }}
            onFocus={(event) => {
              if (!item.disabled) {
                event.currentTarget.style.background = item.danger
                  ? 'color-mix(in srgb, var(--error) 10%, transparent)'
                  : 'var(--overlay-active)';
                event.currentTarget.style.outline = '1px solid var(--accent)';
                event.currentTarget.style.outlineOffset = '-1px';
              }
            }}
            onBlur={(event) => {
              event.currentTarget.style.background = 'transparent';
              event.currentTarget.style.outline = 'none';
            }}
            onMouseEnter={(event) => {
              if (!item.disabled) {
                event.currentTarget.style.background = item.danger
                  ? 'color-mix(in srgb, var(--error) 10%, transparent)'
                  : 'var(--overlay-hover)';
              }
            }}
            onMouseLeave={(event) => {
              if (document.activeElement !== event.currentTarget) {
                event.currentTarget.style.background = 'transparent';
              }
            }}
          >
            {item.icon && (
              <span
                aria-hidden="true"
                style={{
                  display: 'flex',
                  flexShrink: 0,
                  color: item.danger ? 'var(--error)' : 'var(--text-dim)',
                }}
              >
                {item.icon}
              </span>
            )}
            <span style={{ flex: 1, minWidth: 0 }}>{item.label}</span>
            {item.shortcut && <Kbd>{item.shortcut}</Kbd>}
          </button>
        </div>
      ))}
    </div>,
    document.body,
  );
}
