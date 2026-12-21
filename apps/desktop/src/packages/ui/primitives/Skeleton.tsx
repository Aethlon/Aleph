import * as React from 'react';
import { cx } from './_control';

export interface SkeletonProps extends React.HTMLAttributes<HTMLDivElement> {
  width?: number | string;
  height?: number | string;
  circle?: boolean;
}

/** Token-shaded placeholder. Respects reduced motion through controls.css. */
export function Skeleton({ width = '100%', height = 12, circle = false, className, style, ...props }: SkeletonProps) {
  return (
    <div
      aria-hidden
      className={cx('haru-skeleton', className)}
      style={{
        width,
        height,
        borderRadius: circle ? 'var(--radius-pill)' : undefined,
        ...style,
      }}
      {...props}
    />
  );
}
