import type { ReactNode } from 'react';

/**
 * A header action row.
 *
 * Buttons, never text: a panel header is 30px tall and its actions are the
 * small glyphs the IDE already renders (`New file`, `New folder`, `Refresh`).
 * The default class is the IDE's existing `.haru-side-action`, so adopting the
 * component does not repaint the header.
 */
export interface PanelAction {
  id: string;
  label: string;
  icon: ReactNode;
  onSelect: () => void;
  pressed?: boolean;
  disabled?: boolean;
  title?: string;
}

export interface PanelActionsProps {
  actions: PanelAction[];
  className?: string;
  itemClassName?: string;
}

export default function PanelActions({
  actions,
  className = 'haru-side-actions',
  itemClassName = 'haru-side-action',
}: PanelActionsProps) {
  if (actions.length === 0) return null;
  return (
    <div className={className}>
      {actions.map((action) => (
        <button
          key={action.id}
          type="button"
          className={itemClassName}
          title={action.title ?? action.label}
          aria-label={action.label}
          aria-pressed={action.pressed}
          disabled={action.disabled}
          onClick={action.onSelect}
        >
          {action.icon}
        </button>
      ))}
    </div>
  );
}
