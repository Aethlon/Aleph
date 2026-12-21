import * as React from 'react';
import { type CSSProperties, type ReactNode } from 'react';
import { EmptyState } from './EmptyState';

export interface Column<T> {
  id: string;
  header: ReactNode;
  cell: (row: T) => ReactNode;
  width?: number | string;
  align?: 'left' | 'right' | 'center';
}

export interface DataTableProps<T> {
  columns: readonly Column<T>[];
  rows: readonly T[];
  getRowId: (row: T, index: number) => React.Key;
  onRowClick?: (row: T) => void;
  empty?: ReactNode;
  caption?: string;
  style?: CSSProperties;
}

/**
 * Dense, semantic table. Header is sticky, rows are hairline-separated and a
 * clickable row is a real button-like target. No sorting state is owned here:
 * sort `rows` before passing them in.
 */
export function DataTable<T>({ columns, rows, getRowId, onRowClick, empty, caption, style }: DataTableProps<T>) {
  if (rows.length === 0) {
    return <>{empty ?? <EmptyState icon={null} title="No rows." />}</>;
  }
  return (
    <div style={{ overflow: 'auto', minWidth: 0, ...style }}>
      <table style={{ width: '100%', borderCollapse: 'collapse', fontFamily: 'var(--font-sans)', fontSize: 'var(--font-xs)' }}>
        {caption ? <caption style={{ textAlign: 'left', padding: '4px 2px', color: 'var(--text-dim)', fontSize: 'var(--font-2xs)' }}>{caption}</caption> : null}
        <thead>
          <tr>
            {columns.map((column) => (
              <th
                key={column.id}
                scope="col"
                style={{
                  position: 'sticky',
                  top: 0,
                  zIndex: 'var(--z-sticky)',
                  background: 'var(--bg-surface)',
                  color: 'var(--text-dim)',
                  fontWeight: 600,
                  fontSize: 'var(--font-3xs)',
                  letterSpacing: '0.05em',
                  textTransform: 'uppercase',
                  textAlign: column.align ?? 'left',
                  padding: '6px 8px',
                  borderBottom: '1px solid var(--border-subtle)',
                  width: column.width,
                  whiteSpace: 'nowrap',
                }}
              >
                {column.header}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, index) => (
            <tr
              key={getRowId(row, index)}
              onClick={onRowClick ? () => onRowClick(row) : undefined}
              tabIndex={onRowClick ? 0 : undefined}
              onKeyDown={(event) => {
                if (!onRowClick) return;
                if (event.key === 'Enter') onRowClick(row);
              }}
              style={{ cursor: onRowClick ? 'pointer' : undefined }}
              onMouseEnter={(event) => {
                if (onRowClick) event.currentTarget.style.background = 'var(--overlay-hover)';
              }}
              onMouseLeave={(event) => {
                event.currentTarget.style.background = 'transparent';
              }}
            >
              {columns.map((column) => (
                <td
                  key={column.id}
                  style={{
                    padding: '5px 8px',
                    borderBottom: '1px solid var(--border-subtle)',
                    color: 'var(--text-main)',
                    textAlign: column.align ?? 'left',
                    verticalAlign: 'middle',
                    minWidth: 0,
                  }}
                >
                  {column.cell(row)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
