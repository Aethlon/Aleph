import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { motion } from 'framer-motion';
import type { Icon as IconSvgElement } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';

/**
 * Generic activity rail.
 *
 * One vertical, icon-only strip of views. It owns the interaction contract the
 * IDE rail and the ADE rail both need: a roving tab stop per group, arrow /
 * Home / End navigation, `aria-pressed` state, an optional count badge and a
 * portalled tooltip (the rail sits inside panes that clip their children).
 *
 * It deliberately owns no view list: the surface supplies the items, so the
 * IDE's files/git/memory entries and the ADE's project entries are the same
 * component with different data.
 */
export interface ActivityBarItem {
  /** Stable key. */
  id: string;
  icon: IconSvgElement;
  /** Accessible name; also the tooltip sentence. */
  label: string;
  /** Toggle state, mirrored into `aria-pressed`. */
  pressed?: boolean;
  onSelect: () => void;
  /** Keyboard hint for the tooltip. */
  hint?: string | null;
  /** Optional count chip plus the sentence explaining what it counts. */
  badge?: { count: number; hint: string } | null;
  /** Lets the owner measure this button (a menu anchors to it). */
  buttonRef?: (node: HTMLButtonElement | null) => void;
  /** The item opens a menu instead of a view. */
  menu?: boolean;
  disabled?: boolean;
}

export interface ActivityBarGroupProps {
  /** Toolbar name. Also the group's accessible label. */
  label: string;
  items: ActivityBarItem[];
  className?: string;
  itemClassName?: string;
}

function railItemClass(extra?: string): string {
  return `haru-sidebar-item${extra ? ` ${extra}` : ''}`;
}

function ActivityBarButton({
  entry,
  tabIndex,
  onRef,
  itemClassName,
}: {
  entry: ActivityBarItem;
  tabIndex: number;
  onRef: (node: HTMLButtonElement | null) => void;
  itemClassName?: string;
}) {
  const { icon, label, pressed, onClick, hint, badge, buttonRef: onButtonRef, menu, disabled } = {
    ...entry,
    onClick: entry.onSelect,
  };
  const buttonRef = useRef<HTMLButtonElement | null>(null);
  const [tip, setTip] = useState<{ left: number; top: number; side: 'left' | 'right' } | null>(null);

  const showTip = useCallback(() => {
    const rect = buttonRef.current?.getBoundingClientRect();
    if (!rect) return;
    const side: 'left' | 'right' = rect.right + 280 > window.innerWidth ? 'left' : 'right';
    setTip({
      left: side === 'right' ? rect.right + 10 : rect.left - 10,
      top: Math.min(Math.max(rect.top + rect.height / 2, 24), window.innerHeight - 24),
      side,
    });
  }, []);

  const hideTip = useCallback(() => setTip(null), []);

  useEffect(() => {
    if (!tip) return;
    window.addEventListener('scroll', hideTip, true);
    window.addEventListener('resize', hideTip);
    return () => {
      window.removeEventListener('scroll', hideTip, true);
      window.removeEventListener('resize', hideTip);
    };
  }, [tip, hideTip]);

  return (
    <motion.button
      ref={(node) => {
        buttonRef.current = node;
        onButtonRef?.(node);
        onRef(node);
      }}
      type="button"
      whileTap={disabled ? undefined : { scale: 0.94 }}
      transition={{ duration: 0.14, ease: [0.16, 1, 0.3, 1] }}
      onClick={() => {
        hideTip();
        if (!disabled) onClick();
      }}
      title={undefined}
      aria-label={label}
      aria-pressed={pressed ?? false}
      aria-haspopup={menu ? 'menu' : undefined}
      aria-expanded={menu ? (pressed ?? false) : undefined}
      disabled={disabled}
      tabIndex={tabIndex}
      className={railItemClass(`${pressed ? 'active' : ''}${itemClassName ? ` ${itemClassName}` : ''}`.trim())}
      onMouseEnter={showTip}
      onMouseLeave={hideTip}
      onFocus={showTip}
      onBlur={hideTip}
    >
      <span className="haru-sidebar-item-icon">
        <PhosphorIcon icon={icon} size={21} strokeWidth={1.5} />
      </span>
      {badge && badge.count > 0 && (
        <span className="haru-sidebar-item-badge" aria-hidden="true" title={`${badge.count} ${badge.hint}`}>
          {badge.count > 99 ? '99+' : badge.count}
        </span>
      )}
      {tip &&
        createPortal(
          <span
            className="haru-sidebar-item-tooltip"
            aria-hidden="true"
            data-side={tip.side}
            style={{
              left: tip.left,
              top: tip.top,
              transform: tip.side === 'left' ? 'translate(-100%, -50%)' : 'translate(0, -50%)',
            }}
          >
            <span>{label}</span>
            {hint ? <span className="haru-kbd">{hint}</span> : null}
          </span>,
          document.body,
        )}
    </motion.button>
  );
}

/**
 * One arrow-navigable strip of the rail.
 *
 * A toolbar, not a list: arrow keys move between the icons, Home/End jump to
 * the ends, and exactly one item is in the tab order so Tab leaves the rail
 * instead of walking every stopper. The roving cursor follows the pressed
 * item, so tabbing in always lands on the view that is open.
 */
export function ActivityBarGroup({ label, items, className, itemClassName }: ActivityBarGroupProps) {
  const pressedAt = items.findIndex((entry) => entry.pressed);
  const [cursor, setCursor] = useState(() => (pressedAt >= 0 ? pressedAt : 0));
  const nodes = useRef<(HTMLButtonElement | null)[]>([]);

  useEffect(() => {
    if (pressedAt >= 0) setCursor(pressedAt);
  }, [pressedAt]);

  useEffect(() => {
    if (cursor > items.length - 1) setCursor(Math.max(0, items.length - 1));
  }, [items.length, cursor]);

  const focusAt = (index: number) => {
    setCursor(index);
    nodes.current[index]?.focus();
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    const last = items.length - 1;
    switch (event.key) {
      case 'ArrowDown':
      case 'ArrowRight':
        event.preventDefault();
        focusAt(cursor === last ? 0 : cursor + 1);
        break;
      case 'ArrowUp':
      case 'ArrowLeft':
        event.preventDefault();
        focusAt(cursor === 0 ? last : cursor - 1);
        break;
      case 'Home':
        event.preventDefault();
        focusAt(0);
        break;
      case 'End':
        event.preventDefault();
        focusAt(last);
        break;
      default:
    }
  };

  return (
    <div
      className={`haru-sidebar-section${className ? ` ${className}` : ''}`}
      role="toolbar"
      aria-label={label}
      aria-orientation="vertical"
      onKeyDown={onKeyDown}
    >
      {items.map((entry, index) => (
        <ActivityBarButton
          key={entry.id}
          entry={entry}
          itemClassName={itemClassName}
          tabIndex={index === cursor ? 0 : -1}
          onRef={(node) => {
            nodes.current[index] = node;
          }}
        />
      ))}
    </div>
  );
}

export interface ActivityBarProps {
  children: ReactNode;
  className?: string;
  ariaLabel?: string;
}

/** The rail element itself: a flat, always-visible column. */
export function ActivityBar({ children, className, ariaLabel = 'Activity rail' }: ActivityBarProps) {
  return (
    <nav className={`haru-sidebar${className ? ` ${className}` : ''}`} aria-label={ariaLabel}>
      {children}
    </nav>
  );
}

export default ActivityBar;
