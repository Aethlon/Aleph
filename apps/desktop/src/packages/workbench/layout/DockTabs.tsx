import type { ReactNode } from 'react';
import TabStrip, { type TabStripItem, type TabStripProps } from './TabStrip';

/**
 * The dock's tab row.
 *
 * It is `TabStrip` plus the dock's one extra rule: a cap on how many tabs a
 * dock shows at once. Hidden tabs are never dropped silently - the overflow
 * chip reports the count and calls `onOverflow` so the surface can open its
 * launcher.
 */
export type DockTab = TabStripItem;

export interface DockTabsProps extends Omit<TabStripProps, 'items' | 'actions' | 'emptyState'> {
  tabs: DockTab[];
  /** Soft cap. `undefined` shows every tab. */
  maxTabs?: number;
  /** Called when the overflow chip is clicked. */
  onOverflow?: () => void;
  actions?: ReactNode;
}

export default function DockTabs({
  tabs,
  maxTabs,
  onOverflow,
  actions,
  ariaLabel = 'Dock tabs',
  ...rest
}: DockTabsProps) {
  const capped = typeof maxTabs === 'number' && maxTabs >= 0 && tabs.length > maxTabs;
  const visible = capped ? tabs.slice(0, maxTabs) : tabs;
  const hidden = tabs.length - visible.length;

  return (
    <TabStrip
      {...rest}
      items={visible}
      ariaLabel={ariaLabel}
      actions={
        capped || actions ? (
          <>
            {capped ? (
              <button
                type="button"
                className="haru-workbench-dock-overflow"
                title={`${hidden} more tab${hidden === 1 ? '' : 's'}`}
                aria-label={`Show ${hidden} more dock tab${hidden === 1 ? '' : 's'}`}
                onClick={onOverflow}
              >
                +{hidden}
              </button>
            ) : null}
            {actions}
          </>
        ) : undefined
      }
    />
  );
}
