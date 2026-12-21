import { Fragment, type CSSProperties, type ReactNode } from 'react';

export interface BreadcrumbItem {
  label: string;
  href?: string;
  onClick?: () => void;
}

export interface BreadcrumbsProps {
  items: readonly BreadcrumbItem[];
  separator?: ReactNode;
  maxItems?: number;
  style?: CSSProperties;
}

/** Path trail. Collapses the middle into an ellipsis when it gets long. */
export function Breadcrumbs({ items, separator = '/', maxItems = 5, style }: BreadcrumbsProps) {
  const collapsed =
    items.length > maxItems
      ? [items[0], ...items.slice(items.length - (maxItems - 2))]
      : items;
  const hidden = items.length - collapsed.length;

  return (
    <nav aria-label="Breadcrumb" style={style}>
      <ol style={{ display: 'flex', alignItems: 'center', gap: 6, listStyle: 'none', margin: 0, padding: 0, minWidth: 0, flexWrap: 'wrap' }}>
        {collapsed.map((item, index) => {
          const last = index === collapsed.length - 1;
          return (
            <Fragment key={`${item.label}-${index}`}>
              {index > 0 ? (
                <li aria-hidden style={{ color: 'var(--text-faint)', fontSize: 'var(--font-2xs)' }}>
                  {index === 1 && hidden > 0 ? '…' : separator}
                </li>
              ) : null}
              <li style={{ minWidth: 0 }}>
                {last ? (
                  <span aria-current="page" style={{ color: 'var(--text-main)', fontSize: 'var(--font-2xs)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                    {item.label}
                  </span>
                ) : item.href ? (
                  <a href={item.href} style={{ color: 'var(--text-muted)', fontSize: 'var(--font-2xs)', textDecoration: 'none' }}>
                    {item.label}
                  </a>
                ) : (
                  <button
                    type="button"
                    onClick={item.onClick}
                    style={{ color: 'var(--text-muted)', fontSize: 'var(--font-2xs)', background: 'transparent', border: 0, padding: 0, cursor: item.onClick ? 'pointer' : 'default' }}
                  >
                    {item.label}
                  </button>
                )}
              </li>
            </Fragment>
          );
        })}
      </ol>
    </nav>
  );
}
