import type { ReactNode } from 'react';
import DockTabs, { type DockTab } from './DockTabs';
import '../workbench.css';

/**
 * A generic side/bottom dock.
 *
 * Owns the dock's shape - tab row, scrollable body, optional empty state - and
 * nothing about what a tab contains. The ADE's activity dock and the IDE's
 * bottom dock can both be described with it; neither is forced to adopt it.
 */
export interface DockPanelProps {
  tabs: DockTab[];
  activeId: string | null;
  onActivate: (id: string) => void;
  onClose?: (id: string) => void;
  /** Body for the active tab. */
  children?: ReactNode;
  /** Trailing controls in the tab row. */
  headerActions?: ReactNode;
  /** Shown when there is no active tab. */
  emptyState?: ReactNode;
  maxTabs?: number;
  onOverflow?: () => void;
  ariaLabel?: string;
  /** Optional DOM id, for an `aria-controls` pointing at this dock. */
  id?: string;
  className?: string;
  side?: 'left' | 'right' | 'bottom';
}

export default function DockPanel({
  tabs,
  activeId,
  onActivate,
  onClose,
  children,
  headerActions,
  emptyState,
  maxTabs,
  onOverflow,
  ariaLabel = 'Dock',
  id,
  className,
  side = 'right',
}: DockPanelProps) {
  const active = tabs.find((tab) => tab.id === activeId) ?? null;
  return (
    <section
      id={id}
      className={`haru-workbench-dock${className ? ` ${className}` : ''}`}
      data-side={side}
      aria-label={ariaLabel}
    >
      <DockTabs
        tabs={tabs}
        activeId={activeId}
        onActivate={onActivate}
        onClose={onClose}
        maxTabs={maxTabs}
        onOverflow={onOverflow}
        actions={headerActions}
        ariaLabel={`${ariaLabel} tabs`}
      />
      <div className="haru-workbench-dock-body" role="tabpanel" aria-label={active?.label ?? ariaLabel}>
        {active ? (
          children
        ) : (
          <div className="haru-workbench-dock-empty">
            {emptyState ?? 'Nothing is docked here yet.'}
          </div>
        )}
      </div>
    </section>
  );
}
