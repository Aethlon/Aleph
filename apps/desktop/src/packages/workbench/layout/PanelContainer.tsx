import type { ReactNode } from 'react';
import '../workbench.css';

/**
 * The flat container a panel body lives in.
 *
 * Header (title + actions), a body that can scroll or clip, and an optional
 * footer. No border and no radius: the surface ladder and the hairlines do the
 * separating, per docs/UI_STYLE_GUIDE.md §1.
 */
export interface PanelContainerProps {
  title?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  /** Body overflow. `false` is for panes that own their own scrolling. */
  scroll?: boolean;
  className?: string;
  bodyClassName?: string;
  ariaLabel?: string;
}

export default function PanelContainer({
  title,
  actions,
  children,
  footer,
  scroll = true,
  className,
  bodyClassName,
  ariaLabel,
}: PanelContainerProps) {
  return (
    <section
      className={`haru-workbench-panel${className ? ` ${className}` : ''}`}
      aria-label={ariaLabel}
    >
      {title !== undefined || actions !== undefined ? (
        <div className="haru-workbench-panel-header">
          <span className="haru-workbench-panel-title">{title}</span>
          {actions}
        </div>
      ) : null}
      <div
        className={`haru-workbench-panel-body${bodyClassName ? ` ${bodyClassName}` : ''}`}
        data-scroll={scroll ? 'true' : 'false'}
      >
        {children}
      </div>
      {footer ? <div className="haru-workbench-panel-footer">{footer}</div> : null}
    </section>
  );
}
