import * as React from 'react';
import { createPortal } from 'react-dom';
import { XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { IconButton } from './IconButton';
import { cx } from './_control';

export type DrawerSide = 'left' | 'right' | 'bottom';

export interface DrawerProps {
  open: boolean;
  onClose: () => void;
  title?: string;
  /** Accessible name when no visible `title` is rendered. */
  ariaLabel?: string;
  side?: DrawerSide;
  width?: number | string;
  children: React.ReactNode;
  footer?: React.ReactNode;
  className?: string;
}

const FOCUSABLE =
  'a[href],button:not([disabled]),textarea:not([disabled]),input:not([disabled]),select:not([disabled]),[tabindex]:not([tabindex="-1"])';

/**
 * Edge sheet for transient detail. It is an overlay, not a shell pane, so it
 * is the one place elevation is allowed. Escape closes, backdrop click closes,
 * focus moves into the panel on open, Tab is trapped inside it, and focus is
 * handed back to whatever opened it.
 */
export function Drawer({
  open,
  onClose,
  title,
  ariaLabel,
  side = 'right',
  width = 360,
  children,
  footer,
  className,
}: DrawerProps) {
  const panelRef = React.useRef<HTMLDivElement>(null);
  const titleId = React.useId();

  React.useEffect(() => {
    if (!open) return;
    const restore =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const panel = panelRef.current;
    const visible = (element: HTMLElement) => {
      if (element.hasAttribute('hidden')) return false;
      if (element.closest('[aria-hidden="true"]')) return false;
      const computed = window.getComputedStyle(element);
      return computed.display !== 'none' && computed.visibility !== 'hidden';
    };
    const focusable = () =>
      Array.from(panel?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []).filter(visible);

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        onClose();
        return;
      }
      if (event.key !== 'Tab' || !panel) return;
      const items = focusable();
      if (items.length === 0) {
        event.preventDefault();
        panel.focus();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;
      // The panel itself starts focused; treat it as "outside" so both
      // directions land on a real control instead of leaking out.
      const outside = !active || active === panel || !panel.contains(active);
      if (event.shiftKey && (outside || active === first)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (outside || active === last)) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', onKeyDown, true);
    const previous = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    const frame = window.requestAnimationFrame(() => {
      (focusable()[0] ?? panel)?.focus();
    });

    return () => {
      window.cancelAnimationFrame(frame);
      document.removeEventListener('keydown', onKeyDown, true);
      document.body.style.overflow = previous;
      if (restore && document.contains(restore)) restore.focus();
    };
  }, [open, onClose]);

  if (!open || typeof document === 'undefined') return null;

  const edge =
    side === 'bottom'
      ? { left: 0, right: 0, bottom: 0, maxHeight: '80vh' }
      : side === 'left'
        ? { top: 0, bottom: 0, left: 0, width }
        : { top: 0, bottom: 0, right: 0, width };

  return createPortal(
    <>
      <div className="haru-drawer-backdrop" onClick={onClose} />
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={title ? titleId : undefined}
        aria-label={title ? undefined : (ariaLabel ?? 'Details')}
        tabIndex={-1}
        className={cx('haru-drawer', className)}
        style={edge}
      >
        {title ? (
          <header style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
            <h2 id={titleId} style={{ margin: 0, fontSize: 'var(--font-sm)', fontWeight: 600 }}>
              {title}
            </h2>
            <IconButton
              label="Close"
              size="sm"
              icon={<PhosphorIcon icon={XIcon} size={14} strokeWidth={1.8} color="currentColor" />}
              onClick={onClose}
            />
          </header>
        ) : null}
        <div style={{ flex: 1, minHeight: 0, overflow: 'auto' }}>{children}</div>
        {footer ? <footer style={{ flex: '0 0 auto' }}>{footer}</footer> : null}
      </div>
    </>,
    document.body,
  );
}
