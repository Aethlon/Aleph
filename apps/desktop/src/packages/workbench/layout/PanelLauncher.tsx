import { useEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import '../workbench.css';

/**
 * The overflow launcher for a rail or a dock.
 *
 * A portalled menu, because every rail and dock sits inside panes that clip
 * their children. It owns dismissal (outside pointer, Escape, resize, scroll)
 * and keyboard focus, so a surface only supplies the items and an anchor.
 */
export interface PanelLauncherItem {
  id: string;
  label: string;
  icon?: ReactNode;
  active?: boolean;
  disabled?: boolean;
  hint?: string;
  onSelect: () => void;
}

export interface PanelLauncherProps {
  open: boolean;
  onClose: () => void;
  items: PanelLauncherItem[];
  /** Fixed anchor, usually measured from the trigger button. */
  anchor: { left: number; bottom?: number; top?: number } | null;
  ariaLabel?: string;
  className?: string;
  itemClassName?: string;
  /** Classes for the active item, appended to `itemClassName`. */
  activeItemClassName?: string;
  /** The trigger: a pointer down on it must not count as an outside click. */
  ignoreOutsideRef?: { current: HTMLElement | null };
  /** Move focus to the first item on open. Default false (preserves callers). */
  autoFocus?: boolean;
}

export default function PanelLauncher({
  open,
  onClose,
  items,
  anchor,
  ariaLabel = 'More views',
  className = 'haru-sidebar-menu',
  itemClassName = 'haru-sidebar-menu-item',
  activeItemClassName = 'active',
  ignoreOutsideRef,
  autoFocus = false,
}: PanelLauncherProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const firstItemRef = useRef<HTMLButtonElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const dismiss = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (menuRef.current?.contains(target)) return;
      if (ignoreOutsideRef?.current?.contains(target)) return;
      onClose();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        onClose();
      }
    };
    document.addEventListener('mousedown', dismiss);
    window.addEventListener('keydown', onKey);
    window.addEventListener('resize', onClose);
    window.addEventListener('scroll', onClose, true);
    const frame = autoFocus ? requestAnimationFrame(() => firstItemRef.current?.focus()) : null;
    return () => {
      document.removeEventListener('mousedown', dismiss);
      window.removeEventListener('keydown', onKey);
      window.removeEventListener('resize', onClose);
      window.removeEventListener('scroll', onClose, true);
      if (frame !== null) cancelAnimationFrame(frame);
    };
  }, [open, onClose, ignoreOutsideRef, autoFocus]);

  if (!open || !anchor) return null;

  return createPortal(
    <div
      ref={menuRef}
      className={className}
      role="menu"
      aria-label={ariaLabel}
      style={{ left: anchor.left, bottom: anchor.bottom, top: anchor.top }}
    >
      {items.map((item, index) => (
        <button
          key={item.id}
          ref={index === 0 ? firstItemRef : undefined}
          type="button"
          role="menuitem"
          className={`${itemClassName}${item.active ? ` ${activeItemClassName}` : ''}`.trim()}
          disabled={item.disabled}
          onClick={() => {
            onClose();
            item.onSelect();
          }}
        >
          {item.icon}
          <span>{item.label}</span>
          {item.hint ? <span className="haru-workbench-launcher-hint">{item.hint}</span> : null}
        </button>
      ))}
    </div>,
    document.body,
  );
}
