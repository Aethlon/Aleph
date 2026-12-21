import type { KeyboardEvent, ReactNode } from 'react';

/**
 * One tab in a `TabStrip`.
 *
 * The tab itself is the focusable `role="tab"` element; the close affordance is
 * a nested button (valid because the tab is not a `<button>`), so closing a tab
 * never activates it by accident.
 */
export interface WorkspaceTabProps {
  id: string;
  label: string;
  active?: boolean;
  /** Roving tab stop. Only one tab in a strip is `0`. */
  tabIndex?: number;
  onActivate?: (id: string) => void;
  onClose?: (id: string) => void;
  onKeyDown?: (event: KeyboardEvent<HTMLDivElement>, id: string) => void;
  closable?: boolean;
  dirty?: boolean;
  disabled?: boolean;
  icon?: ReactNode;
  badge?: ReactNode;
  title?: string;
  className?: string;
}

export default function WorkspaceTab({
  id,
  label,
  active = false,
  tabIndex = -1,
  onActivate,
  onClose,
  onKeyDown,
  closable = false,
  dirty = false,
  disabled = false,
  icon,
  badge,
  title,
  className,
}: WorkspaceTabProps) {
  const activate = () => {
    if (!disabled) onActivate?.(id);
  };

  return (
    <div
      role="tab"
      id={`workspace-tab-${id}`}
      aria-selected={active}
      aria-disabled={disabled || undefined}
      tabIndex={disabled ? -1 : tabIndex}
      data-active={active ? 'true' : 'false'}
      title={title ?? label}
      className={`haru-workspace-tab${className ? ` ${className}` : ''}`}
      onClick={activate}
      onAuxClick={(event) => {
        if (event.button === 1 && closable) {
          event.preventDefault();
          onClose?.(id);
        }
      }}
      onKeyDown={(event) => {
        onKeyDown?.(event, id);
        if (event.defaultPrevented) return;
        if (event.key === 'Enter' || event.key === ' ') {
          event.preventDefault();
          activate();
        } else if (event.key === 'Delete' && closable) {
          event.preventDefault();
          onClose?.(id);
        }
      }}
    >
      {icon ? <span className="haru-workspace-tab-icon">{icon}</span> : null}
      <span className="haru-workspace-tab-label">{label}</span>
      {badge ? <span className="haru-workspace-tab-badge">{badge}</span> : null}
      {dirty ? <span className="haru-workspace-tab-dirty" aria-label="Unsaved changes" /> : null}
      {closable ? (
        <button
          type="button"
          className="haru-workspace-tab-close"
          aria-label={`Close ${label}`}
          tabIndex={-1}
          onClick={(event) => {
            event.stopPropagation();
            onClose?.(id);
          }}
        >
          <span aria-hidden="true">×</span>
        </button>
      ) : null}
    </div>
  );
}
