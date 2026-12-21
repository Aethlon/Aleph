import * as React from 'react';
import { type CSSProperties } from 'react';

export interface VirtualListProps<T> {
  items: readonly T[];
  /** Fixed row height in px; the windowing math assumes it. */
  itemHeight: number;
  height: number;
  renderItem: (item: T, index: number) => React.ReactNode;
  overscan?: number;
  getKey?: (item: T, index: number) => React.Key;
  empty?: React.ReactNode;
  style?: CSSProperties;
  'aria-label'?: string;
}

/**
 * Fixed-height windowed list. Only the visible slice plus overscan mounts, so
 * long logs and run lists stay cheap without a third-party virtualiser.
 */
export function VirtualList<T>({
  items,
  itemHeight,
  height,
  renderItem,
  overscan = 4,
  getKey,
  empty,
  style,
  'aria-label': ariaLabel,
}: VirtualListProps<T>) {
  const [scrollTop, setScrollTop] = React.useState(0);

  const start = Math.max(0, Math.floor(scrollTop / itemHeight) - overscan);
  const visible = Math.ceil(height / itemHeight) + overscan * 2;
  const end = Math.min(items.length, start + visible);

  if (items.length === 0) return <div style={style}>{empty}</div>;

  return (
    <div
      role="list"
      aria-label={ariaLabel}
      onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
      style={{ height, overflowY: 'auto', position: 'relative', ...style }}
    >
      <div style={{ height: items.length * itemHeight, position: 'relative' }}>
        {items.slice(start, end).map((item, offset) => {
          const index = start + offset;
          return (
            <div
              key={getKey ? getKey(item, index) : index}
              role="listitem"
              style={{ position: 'absolute', top: index * itemHeight, left: 0, right: 0, height: itemHeight }}
            >
              {renderItem(item, index)}
            </div>
          );
        })}
      </div>
    </div>
  );
}
