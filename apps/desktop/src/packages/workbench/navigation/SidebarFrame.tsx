import type { ReactNode } from 'react';

/**
 * Generic rail + side panel frame.
 *
 * Both shells use the same shape: a narrow, always-visible rail and a
 * resizable side view that only exists while a view is open. The frame owns
 * that rule once, so a closed pane renders no content and no header, and the
 * caller supplies the rail, header actions, body and optional footer.
 */
export interface SidebarFrameProps {
  /** Always rendered. */
  rail: ReactNode;
  /** Whether the side panel is open. Closed means rail-only. */
  open?: boolean;
  /** Header row (actions). Rendered whenever the panel is open. */
  header?: ReactNode;
  /** Content between the header and the body (e.g. a context strip). */
  beforeBody?: ReactNode;
  /** The panel body. */
  body?: ReactNode;
  /** Optional footer inside the side panel. */
  footer?: ReactNode;
  className?: string;
  railClassName?: string;
  contentClassName?: string;
  headerClassName?: string;
  /** Accessible name for the side panel region. */
  ariaLabel?: string;
}

export default function SidebarFrame({
  rail,
  open = true,
  header,
  beforeBody,
  body,
  footer,
  className,
  railClassName,
  contentClassName = 'haru-side-content',
  headerClassName = 'haru-side-panel-header',
  ariaLabel,
}: SidebarFrameProps) {
  return (
    <div className={`haru-workbench-sidebar-frame${className ? ` ${className}` : ''}`}>
      <div className={`haru-workbench-rail${railClassName ? ` ${railClassName}` : ''}`}>{rail}</div>
      {open ? (
        <section className={contentClassName} aria-label={ariaLabel}>
          <div className={headerClassName}>{header}</div>
          {beforeBody}
          {body}
          {footer}
        </section>
      ) : null}
    </div>
  );
}
