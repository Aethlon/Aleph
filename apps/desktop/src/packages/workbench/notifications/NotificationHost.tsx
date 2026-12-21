import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import '../workbench.css';

/**
 * Surface-agnostic notifications.
 *
 * The IDE's `Toasts` is wired to the app store; this host is the shared shape
 * the two surfaces can agree on: an item list, an optional action, a dismiss
 * channel and per-item auto-dismiss. The queue hook owns the list so a surface
 * can adopt it without duplicating the add/remove bookkeeping.
 */
export type NotificationTone = 'info' | 'success' | 'warning' | 'error';

export interface NotificationAction {
  label: string;
  onSelect: () => void;
}

export interface NotificationItem {
  id: string;
  message: ReactNode;
  tone?: NotificationTone;
  /** Auto-dismiss delay. Omit to keep it until dismissed. */
  timeoutMs?: number;
  action?: NotificationAction;
}

export interface NotificationQueue {
  items: NotificationItem[];
  notify: (item: Omit<NotificationItem, 'id'> & { id?: string }) => string;
  dismiss: (id: string) => void;
  clear: () => void;
}

let notificationSeq = 0;

export function useNotificationQueue(initial: NotificationItem[] = []): NotificationQueue {
  const [items, setItems] = useState<NotificationItem[]>(initial);

  const notify = useCallback((item: Omit<NotificationItem, 'id'> & { id?: string }) => {
    const id = item.id ?? `notification-${++notificationSeq}`;
    setItems((prev) => [...prev.filter((entry) => entry.id !== id), { ...item, id }]);
    return id;
  }, []);

  const dismiss = useCallback((id: string) => {
    setItems((prev) => prev.filter((entry) => entry.id !== id));
  }, []);

  const clear = useCallback(() => setItems([]), []);

  return useMemo(() => ({ items, notify, dismiss, clear }), [items, notify, dismiss, clear]);
}

export interface NotificationHostProps {
  items: NotificationItem[];
  onDismiss: (id: string) => void;
  className?: string;
  ariaLabel?: string;
  /** Cap visible items; the oldest are hidden first. */
  max?: number;
}

export default function NotificationHost({
  items,
  onDismiss,
  className,
  ariaLabel = 'Notifications',
  max = 4,
}: NotificationHostProps) {
  const visible = items.slice(-max);
  const hasError = visible.some((item) => item.tone === 'error');

  // One timer per auto-dismissing item. A re-render with the same ids does not
  // restart them because the dependency is the id/timeout pair.
  useEffect(() => {
    const timers = visible
      .filter((item) => typeof item.timeoutMs === 'number' && item.timeoutMs > 0)
      .map((item) => window.setTimeout(() => onDismiss(item.id), item.timeoutMs));
    return () => timers.forEach((timer) => window.clearTimeout(timer));
  }, [visible, onDismiss]);

  if (visible.length === 0) return null;

  return (
    <div
      className={`haru-workbench-notifications${className ? ` ${className}` : ''}`}
      role={hasError ? 'alert' : 'status'}
      aria-live={hasError ? 'assertive' : 'polite'}
      aria-relevant="additions text"
      aria-label={ariaLabel}
    >
      {visible.map((item) => (
        <div
          key={item.id}
          className="haru-workbench-notification"
          data-tone={item.tone ?? 'info'}
        >
          <span className="haru-workbench-notification-message">{item.message}</span>
          {item.action ? (
            <button
              type="button"
              className="haru-workbench-notification-action"
              onClick={() => {
                item.action?.onSelect();
                onDismiss(item.id);
              }}
            >
              {item.action.label}
            </button>
          ) : null}
          <button
            type="button"
            className="haru-workbench-notification-close"
            aria-label="Dismiss notification"
            onClick={() => onDismiss(item.id)}
          >
            <span aria-hidden="true">×</span>
          </button>
        </div>
      ))}
    </div>
  );
}
