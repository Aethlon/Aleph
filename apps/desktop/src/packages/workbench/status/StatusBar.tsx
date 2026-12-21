import type { ReactNode } from 'react';
import '../workbench.css';

/**
 * A status bar, generic over its items.
 *
 * The IDE's `BottomStatus` is the richest implementation and stays the IDE's
 * content; this component is the shared shape (a flat footer bar with a start
 * and an end group) so the ADE can gain one without copying the IDE's.
 */
export interface StatusBarProps {
  children?: ReactNode;
  /** Right-aligned group. */
  end?: ReactNode;
  className?: string;
  ariaLabel?: string;
  /** Announce content changes to assistive tech. */
  live?: boolean;
}

export default function StatusBar({
  children,
  end,
  className,
  ariaLabel = 'Workspace status',
  live = false,
}: StatusBarProps) {
  return (
    <div
      className={`haru-workbench-statusbar${className ? ` ${className}` : ''}`}
      role="status"
      aria-live={live ? 'polite' : undefined}
      aria-label={ariaLabel}
    >
      <div className="haru-workbench-status-group" data-align="start">
        {children}
      </div>
      {end ? (
        <div className="haru-workbench-status-group" data-align="end">
          {end}
        </div>
      ) : null}
    </div>
  );
}
