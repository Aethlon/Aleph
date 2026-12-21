import { useMemo, useRef, type KeyboardEvent, type ReactNode } from 'react';
import WorkspaceTab from './WorkspaceTab';
import '../workbench.css';

/**
 * An accessible, controlled tab strip.
 *
 * Behaviour, not chrome: one roving tab stop, Left/Right (and Up/Down for a
 * vertical strip) with wrapping, Home/End, Delete to close, and middle-click to
 * close. Arrow keys move focus; Enter/Space/click activates, so a strip of
 * expensive panels does not mount one per keystroke.
 */
export interface TabStripItem {
  id: string;
  label: string;
  icon?: ReactNode;
  badge?: ReactNode;
  dirty?: boolean;
  closable?: boolean;
  disabled?: boolean;
  title?: string;
}

export interface TabStripProps {
  items: TabStripItem[];
  activeId: string | null;
  onActivate: (id: string) => void;
  onClose?: (id: string) => void;
  /** Optional trailing controls (new tab, overflow, ...). */
  actions?: ReactNode;
  /** Shown when `items` is empty. */
  emptyState?: ReactNode;
  orientation?: 'horizontal' | 'vertical';
  ariaLabel?: string;
  className?: string;
}

export default function TabStrip({
  items,
  activeId,
  onActivate,
  onClose,
  actions,
  emptyState,
  orientation = 'horizontal',
  ariaLabel = 'Tabs',
  className,
}: TabStripProps) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const activeIndex = useMemo(() => items.findIndex((item) => item.id === activeId), [items, activeId]);
  const tabStop = activeIndex >= 0 ? activeIndex : 0;

  const focusAt = (index: number) => {
    const tabs = listRef.current?.querySelectorAll<HTMLElement>('[role="tab"]');
    if (!tabs || tabs.length === 0) return;
    const next = ((index % tabs.length) + tabs.length) % tabs.length;
    tabs[next]?.focus();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>, id: string) => {
    const index = items.findIndex((item) => item.id === id);
    if (index < 0) return;
    const next = orientation === 'vertical' ? 'ArrowDown' : 'ArrowRight';
    const prev = orientation === 'vertical' ? 'ArrowUp' : 'ArrowLeft';
    switch (event.key) {
      case next:
        event.preventDefault();
        focusAt(index + 1);
        break;
      case prev:
        event.preventDefault();
        focusAt(index - 1);
        break;
      case 'Home':
        event.preventDefault();
        focusAt(0);
        break;
      case 'End':
        event.preventDefault();
        focusAt(items.length - 1);
        break;
      case 'Delete':
        if (onClose && items[index]?.closable !== false) {
          event.preventDefault();
          onClose(id);
        }
        break;
      default:
    }
  };

  return (
    <div
      className={`haru-workbench-tabstrip${className ? ` ${className}` : ''}`}
      data-orientation={orientation}
    >
      <div
        ref={listRef}
        className="haru-workbench-tabstrip-list"
        role="tablist"
        aria-label={ariaLabel}
        aria-orientation={orientation}
      >
        {items.length === 0 ? (
          <span className="haru-workbench-tabstrip-empty">{emptyState ?? 'No tabs'}</span>
        ) : (
          items.map((item, index) => (
            <WorkspaceTab
              key={item.id}
              id={item.id}
              label={item.label}
              active={item.id === activeId}
              tabIndex={index === tabStop ? 0 : -1}
              onActivate={onActivate}
              onClose={onClose}
              onKeyDown={onKeyDown}
              closable={item.closable ?? false}
              dirty={item.dirty}
              disabled={item.disabled}
              icon={item.icon}
              badge={item.badge}
              title={item.title}
            />
          ))
        )}
      </div>
      {actions ? <div className="haru-workbench-tabstrip-actions">{actions}</div> : null}
    </div>
  );
}
