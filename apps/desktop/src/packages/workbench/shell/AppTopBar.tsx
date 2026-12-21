import type { CSSProperties, ReactNode } from 'react';

/**
 * Shared slot API for the top bar of both surfaces.
 *
 * It owns only the row structure: `left`, an optional flex spacer, `center`
 * and `right`. Each shell keeps its own class names and styling, so the ADE's
 * flat menubar and the IDE's titlebar stay visually what they were; what they
 * share is the slot contract and the drag-region placement.
 */
export interface AppTopBarProps {
  left?: ReactNode;
  center?: ReactNode;
  right?: ReactNode;
  /** Element to render. Defaults to `header`. */
  as?: 'header' | 'div';
  className?: string;
  leftClassName?: string;
  centerClassName?: string;
  rightClassName?: string;
  /** Mark the bar and its spacer as Tauri drag regions. */
  dragRegion?: boolean;
  /** Render the flex spacer between `left`/`center` and `right`. Default true. */
  spacer?: boolean;
  spacerClassName?: string;
  ariaLabel?: string;
  style?: CSSProperties;
}

export default function AppTopBar({
  left,
  center,
  right,
  as = 'header',
  className,
  leftClassName,
  centerClassName,
  rightClassName,
  dragRegion = false,
  spacer = true,
  spacerClassName = 'haru-topbar-spacer',
  ariaLabel,
  style,
}: AppTopBarProps) {
  const Tag = as;
  const wrap = (node: ReactNode, slotClassName: string | undefined) => {
    if (node === undefined || node === null) return null;
    return slotClassName ? <div className={slotClassName}>{node}</div> : node;
  };

  return (
    <Tag
      className={className}
      aria-label={ariaLabel}
      style={style}
      {...(dragRegion ? { 'data-tauri-drag-region': true } : {})}
    >
      {wrap(left, leftClassName)}
      {spacer ? <div className={spacerClassName} data-tauri-drag-region /> : null}
      {wrap(center, centerClassName)}
      {wrap(right, rightClassName)}
    </Tag>
  );
}
