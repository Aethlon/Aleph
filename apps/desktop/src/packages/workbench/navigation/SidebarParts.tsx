import type { ButtonHTMLAttributes, ReactNode } from 'react';
import '../workbench.css';

/**
 * The small vocabulary a side view is made of: a header row, collapsible
 * sections, items and a footer. They are structural only - a surface decides
 * what goes in them - and borderless: separation is a hairline, state is an
 * alpha overlay.
 */

export interface SidebarHeaderProps {
  children?: ReactNode;
  /** Trailing controls, e.g. a PanelActions row. */
  actions?: ReactNode;
  className?: string;
}

export function SidebarHeader({ children, actions, className }: SidebarHeaderProps) {
  return (
    <div className={`haru-workbench-sidebar-header${className ? ` ${className}` : ''}`}>
      <div className="haru-workbench-sidebar-header-main">{children}</div>
      {actions ? <div className="haru-workbench-sidebar-header-actions">{actions}</div> : null}
    </div>
  );
}

export interface SidebarSectionProps {
  title: ReactNode;
  children?: ReactNode;
  /** Controlled expansion. Omit for an always-open section. */
  expanded?: boolean;
  onToggle?: () => void;
  /** Small count or state on the right of the title row. */
  meta?: ReactNode;
  /** Leading glyph for the title row. */
  icon?: ReactNode;
  className?: string;
  bodyClassName?: string;
}

export function SidebarSection({
  title,
  children,
  expanded,
  onToggle,
  meta,
  icon,
  className,
  bodyClassName,
}: SidebarSectionProps) {
  const collapsible = typeof expanded === 'boolean' && onToggle !== undefined;
  const open = collapsible ? expanded : true;
  return (
    <section className={`haru-workbench-sidebar-section${className ? ` ${className}` : ''}`}>
      {collapsible ? (
        <button
          type="button"
          className="haru-workbench-sidebar-section-title"
          aria-expanded={open}
          onClick={onToggle}
        >
          {icon ? <span className="haru-workbench-sidebar-section-icon">{icon}</span> : null}
          <span className="haru-workbench-sidebar-section-label">{title}</span>
          {meta ? <span className="haru-workbench-sidebar-section-meta">{meta}</span> : null}
        </button>
      ) : (
        <div className="haru-workbench-sidebar-section-title">
          {icon ? <span className="haru-workbench-sidebar-section-icon">{icon}</span> : null}
          <span className="haru-workbench-sidebar-section-label">{title}</span>
          {meta ? <span className="haru-workbench-sidebar-section-meta">{meta}</span> : null}
        </div>
      )}
      {open ? (
        <div className={`haru-workbench-sidebar-section-body${bodyClassName ? ` ${bodyClassName}` : ''}`}>
          {children}
        </div>
      ) : null}
    </section>
  );
}

export interface SidebarItemProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'children'> {
  icon?: ReactNode;
  label: ReactNode;
  active?: boolean;
  badge?: ReactNode;
  /** Secondary text under the label. */
  description?: ReactNode;
}

export function SidebarItem({
  icon,
  label,
  active = false,
  badge,
  description,
  className,
  type = 'button',
  ...rest
}: SidebarItemProps) {
  return (
    <button
      {...rest}
      type={type}
      className={`haru-workbench-sidebar-item${active ? ' is-active' : ''}${className ? ` ${className}` : ''}`}
      aria-pressed={rest['aria-pressed'] ?? active}
    >
      {icon ? <span className="haru-workbench-sidebar-item-icon">{icon}</span> : null}
      <span className="haru-workbench-sidebar-item-text">
        <span className="haru-workbench-sidebar-item-label">{label}</span>
        {description ? (
          <span className="haru-workbench-sidebar-item-description">{description}</span>
        ) : null}
      </span>
      {badge ? <span className="haru-workbench-sidebar-item-badge">{badge}</span> : null}
    </button>
  );
}

export interface SidebarFooterProps {
  children: ReactNode;
  className?: string;
}

export function SidebarFooter({ children, className }: SidebarFooterProps) {
  return (
    <div className={`haru-workbench-sidebar-footer${className ? ` ${className}` : ''}`}>{children}</div>
  );
}
