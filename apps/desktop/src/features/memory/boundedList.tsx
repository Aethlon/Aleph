import { useState } from 'react';

/** Rows a memory list renders before it pages. */
export const MEMORY_LIST_LIMIT = 120;

export interface BoundedList<T> {
  /** The rows to render right now. */
  visible: readonly T[];
  /** How many rows the limit is holding back. */
  hidden: number;
  /** Drop the limit for this list. */
  showAll: () => void;
}

/**
 * Bound a list that comes straight from a database read.
 *
 * Every memory view renders one card per row, and most cards are a
 * `motion.div`: a table with thousands of rows was thousands of React elements
 * and thousands of animations mounted in one commit. The first `limit` render by
 * default and the rest is one explicit action away - a bound, never a silent
 * truncation.
 */
export function useBoundedList<T>(items: readonly T[], limit = MEMORY_LIST_LIMIT): BoundedList<T> {
  const [expanded, setExpanded] = useState(false);
  const visible = expanded ? items : items.slice(0, limit);
  return {
    visible,
    hidden: Math.max(0, items.length - visible.length),
    showAll: () => setExpanded(true),
  };
}

/** The "there is more" row every bounded list ends with. */
export function ListOverflow({ hidden, onShowAll }: { hidden: number; onShowAll: () => void }) {
  if (hidden <= 0) return null;
  return (
    <button type="button" className="haru-memory-tool-btn" onClick={onShowAll}>
      Show {hidden} more
    </button>
  );
}
