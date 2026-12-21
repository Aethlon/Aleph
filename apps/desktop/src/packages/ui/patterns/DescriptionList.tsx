import { type CSSProperties, type ReactNode } from 'react';

export interface DescriptionItem {
  term: ReactNode;
  description: ReactNode;
}

export interface DescriptionListProps {
  items: readonly DescriptionItem[];
  /** `rows` stacks term over description; `columns` puts them side by side. */
  layout?: 'rows' | 'columns';
  style?: CSSProperties;
}

/** Semantic term/description pairs for details panes. */
export function DescriptionList({ items, layout = 'columns', style }: DescriptionListProps) {
  return (
    <dl
      style={{
        display: 'grid',
        gridTemplateColumns: layout === 'columns' ? 'minmax(90px, max-content) 1fr' : '1fr',
        gap: layout === 'columns' ? '6px 12px' : 10,
        margin: 0,
        minWidth: 0,
        ...style,
      }}
    >
      {items.map((item, index) => (
        <div key={index} style={{ display: 'contents' }}>
          <dt style={{ color: 'var(--text-dim)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-2xs)', minWidth: 0 }}>
            {item.term}
          </dt>
          <dd style={{ margin: 0, color: 'var(--text-main)', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-xs)', minWidth: 0, wordBreak: 'break-word' }}>
            {item.description}
          </dd>
        </div>
      ))}
    </dl>
  );
}
