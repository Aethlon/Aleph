import type { CSSProperties, ReactNode } from 'react';
import { motion } from 'framer-motion';
import type { SurfaceId } from '../types';
import '../workbench.css';

/**
 * The AppShell foundation.
 *
 * Both surfaces are one window with one shell skeleton: a full-height column
 * that owns the top bar, a workspace row, and the optional footer. This
 * component only provides that skeleton and the surface marker; each shell
 * still renders its own chrome into it, so the IDE's titlebar and the ADE's
 * menubar keep their own markup and styling.
 *
 * It is borderless by construction: the skeleton paints `--bg-deep`, and every
 * separator is a hairline drawn by the child that owns the boundary (the top
 * bar, the status bar, a resize handle).
 */
export interface WorkbenchShellProps {
  /** Which surface owns this shell. Mirrors `data-surface`. */
  surface: SurfaceId;
  children: ReactNode;
  className?: string;
  /** The workspace row. Omit to let the children own the whole body. */
  row?: ReactNode;
  /** Footer slot, typically a StatusBar. */
  footer?: ReactNode;
  /** Fade the shell in once on mount, as the IDE always has. */
  animateIn?: boolean;
  style?: CSSProperties;
  ariaLabel?: string;
}

export default function WorkbenchShell({
  surface,
  children,
  className,
  row,
  footer,
  animateIn = false,
  style,
  ariaLabel,
}: WorkbenchShellProps) {
  const content = (
    <>
      {children}
      {row !== undefined ? <div className="haru-workbench-row">{row}</div> : null}
      {footer}
    </>
  );

  if (!animateIn) {
    return (
      <div
        className={`haru-workbench-shell${className ? ` ${className}` : ''}`}
        data-surface={surface}
        aria-label={ariaLabel}
        style={style}
      >
        {content}
      </div>
    );
  }

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      transition={{ duration: 0.35 }}
      className={`haru-workbench-shell${className ? ` ${className}` : ''}`}
      data-surface={surface}
      aria-label={ariaLabel}
      style={style}
    >
      {content}
    </motion.div>
  );
}
