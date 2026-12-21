import * as React from 'react';
import { cx } from './_control';

export interface AspectRatioProps extends React.HTMLAttributes<HTMLDivElement> {
  /** width / height. Defaults to a square. */
  ratio?: number;
}

/**
 * A ratio box.
 *
 * Upstream is `@radix-ui/react-aspect-ratio`; that package is not a HARU
 * dependency, so this is a HARU-owned implementation. It uses the native CSS
 * `aspect-ratio` property and absolutely positions its children so a media
 * element can fill the box without stretching the ratio.
 */
export const AspectRatio = React.forwardRef<HTMLDivElement, AspectRatioProps>(
  ({ ratio = 1, className, style, children, ...props }, ref) => (
    <div
      ref={ref}
      className={cx('haru-aspect-ratio', className)}
      style={{ position: 'relative', width: '100%', aspectRatio: String(ratio), ...style }}
      {...props}
    >
      {children != null ? (
        <div style={{ position: 'absolute', inset: 0, minWidth: 0, minHeight: 0 }}>
          {children}
        </div>
      ) : null}
    </div>
  ),
);
AspectRatio.displayName = 'AspectRatio';
