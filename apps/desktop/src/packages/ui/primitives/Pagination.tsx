import * as React from 'react';
import { CaretLeftIcon, CaretRightIcon, DotsThreeIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { cx } from './_control';
import './pagination.css';

export type PaginationItem = number | 'ellipsis';

export interface PaginationProps
  extends Omit<React.HTMLAttributes<HTMLElement>, 'onChange'> {
  page: number;
  pageCount: number;
  onPageChange?: (page: number) => void;
  /** Pages shown on each side of the current page. */
  siblingCount?: number;
  /** Pages always shown at each end. */
  boundaryCount?: number;
  disabled?: boolean;
  label?: string;
  showEdges?: boolean;
}

function range(start: number, end: number): number[] {
  if (end < start) return [];
  return Array.from({ length: end - start + 1 }, (_, index) => start + index);
}

/** The page numbers (and ellipses) a pager should render for a given page. */
export function getPaginationRange(
  page: number,
  pageCount: number,
  siblingCount = 1,
  boundaryCount = 1,
): PaginationItem[] {
  if (pageCount <= 0) return [];
  const current = Math.min(Math.max(page, 1), pageCount);
  const startPages = range(1, Math.min(boundaryCount, pageCount));
  const endPages = range(
    Math.max(pageCount - boundaryCount + 1, boundaryCount + 1),
    pageCount,
  );

  const siblingsStart = Math.max(
    Math.min(current - siblingCount, pageCount - boundaryCount - siblingCount * 2),
    boundaryCount + 2,
  );
  const siblingsEnd = Math.min(
    Math.max(current + siblingCount, boundaryCount + siblingCount * 2 + 1),
    endPages.length > 0 ? endPages[0] - 2 : pageCount - 1,
  );

  const items: PaginationItem[] = [...startPages];
  if (siblingsStart > boundaryCount + 2) items.push('ellipsis');
  else if (boundaryCount + 1 < pageCount - boundaryCount) items.push(boundaryCount + 1);
  items.push(...range(siblingsStart, siblingsEnd));
  if (siblingsEnd < pageCount - boundaryCount - 1) items.push('ellipsis');
  else if (pageCount - boundaryCount > boundaryCount) items.push(pageCount - boundaryCount);
  items.push(...endPages);

  return items.filter((item, index, all) => item !== 'ellipsis' || all[index - 1] !== 'ellipsis');
}

/**
 * Accessible page controls.
 *
 * Upstream shadcn `Pagination` is a set of compound pieces over a `<nav>`; this
 * HARU-owned version keeps the same semantics in one prop-driven control:
 * `nav[aria-label] > ul > li > button`, `aria-current="page"` on the active
 * page and disabled edge buttons. Every control is a native button, so
 * keyboard and focus behaviour come from the platform.
 */
export function Pagination({
  page,
  pageCount,
  onPageChange,
  siblingCount = 1,
  boundaryCount = 1,
  disabled = false,
  label = 'Pagination',
  showEdges = true,
  className,
  ...props
}: PaginationProps) {
  const current = pageCount > 0 ? Math.min(Math.max(page, 1), pageCount) : 1;
  const items = getPaginationRange(current, pageCount, siblingCount, boundaryCount);
  const canPrevious = !disabled && current > 1;
  const canNext = !disabled && current < pageCount;

  return (
    <nav aria-label={label} className={cx('haru-pagination', className)} {...props}>
      <ul className="haru-pagination-list">
        {showEdges ? (
          <li>
            <button
              type="button"
              className="haru-pagination-link haru-pagination-edge"
              aria-label="Previous page"
              disabled={!canPrevious}
              onClick={() => canPrevious && onPageChange?.(current - 1)}
            >
              <PhosphorIcon icon={CaretLeftIcon} size={12} strokeWidth={1.8} />
            </button>
          </li>
        ) : null}
        {items.map((item, index) =>
          item === 'ellipsis' ? (
            <li key={`ellipsis-${index}`}>
              <span className="haru-pagination-ellipsis" aria-hidden="true">
                <PhosphorIcon icon={DotsThreeIcon} size={14} strokeWidth={1.8} />
              </span>
              <span className="haru-pagination-sr">More pages</span>
            </li>
          ) : (
            <li key={item}>
              <button
                type="button"
                className="haru-pagination-link"
                aria-label={`Page ${item}`}
                aria-current={item === current ? 'page' : undefined}
                disabled={disabled}
                onClick={() => onPageChange?.(item)}
              >
                {item}
              </button>
            </li>
          ),
        )}
        {showEdges ? (
          <li>
            <button
              type="button"
              className="haru-pagination-link haru-pagination-edge"
              aria-label="Next page"
              disabled={!canNext}
              onClick={() => canNext && onPageChange?.(current + 1)}
            >
              <PhosphorIcon icon={CaretRightIcon} size={12} strokeWidth={1.8} />
            </button>
          </li>
        ) : null}
      </ul>
    </nav>
  );
}
