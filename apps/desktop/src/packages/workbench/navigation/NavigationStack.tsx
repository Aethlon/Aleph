import { useCallback, useMemo, useState, type ReactNode } from 'react';
import '../workbench.css';

/**
 * A bounded view stack.
 *
 * Surfaces that drill into a subject (a thread, a file, a settings page) need
 * "back" without a router. This stack is the smallest honest version: entries
 * are pushed by id and an entry already in the stack is moved to the top
 * instead of duplicated, so reopening a view never grows a second copy of it.
 */
export interface NavigationEntry {
  /** Stable id; also the identity used to de-duplicate. */
  id: string;
  title: string;
  /** Optional payload carried with the entry (a path, a thread id, ...). */
  data?: unknown;
}

export interface NavigationStackState {
  stack: NavigationEntry[];
  current: NavigationEntry | null;
  canGoBack: boolean;
  push: (entry: NavigationEntry) => void;
  pop: () => NavigationEntry | undefined;
  replace: (entry: NavigationEntry) => void;
  reset: (entries?: NavigationEntry[]) => void;
}

/** Depth cap: a runaway push loop must not grow unbounded. */
export const NAVIGATION_STACK_LIMIT = 32;

export function useNavigationStack(initial: NavigationEntry[] = []): NavigationStackState {
  const [stack, setStack] = useState<NavigationEntry[]>(() => initial.slice(-NAVIGATION_STACK_LIMIT));

  const push = useCallback((entry: NavigationEntry) => {
    setStack((prev) => {
      const without = prev.filter((item) => item.id !== entry.id);
      return [...without, entry].slice(-NAVIGATION_STACK_LIMIT);
    });
  }, []);

  const pop = useCallback(() => {
    if (stack.length <= 1) return undefined;
    const removed = stack[stack.length - 1];
    setStack(stack.slice(0, -1));
    return removed;
  }, [stack]);

  const replace = useCallback((entry: NavigationEntry) => {
    setStack((prev) => (prev.length === 0 ? [entry] : [...prev.slice(0, -1), entry]));
  }, []);

  const reset = useCallback((entries: NavigationEntry[] = []) => {
    setStack(entries.slice(-NAVIGATION_STACK_LIMIT));
  }, []);

  return useMemo(
    () => ({
      stack,
      current: stack[stack.length - 1] ?? null,
      canGoBack: stack.length > 1,
      push,
      pop,
      replace,
      reset,
    }),
    [stack, push, pop, replace, reset],
  );
}

export interface NavigationStackProps extends NavigationStackState {
  /** Renders the current entry. */
  renderEntry?: (entry: NavigationEntry) => ReactNode;
  /** Content override when `renderEntry` is not given. */
  children?: ReactNode;
  className?: string;
  backLabel?: string;
}

/**
 * The stack's chrome: a hairline bar with a back affordance, the current
 * title and the depth, over the current entry's body. It renders nothing when
 * the stack is empty.
 */
export default function NavigationStack({
  current,
  canGoBack,
  pop,
  renderEntry,
  children,
  className,
  backLabel = 'Back',
}: NavigationStackProps) {
  if (!current) return null;
  return (
    <div className={`haru-workbench-navstack${className ? ` ${className}` : ''}`}>
      <div className="haru-workbench-navstack-bar">
        {canGoBack && (
          <button type="button" className="haru-workbench-navstack-back" onClick={() => pop()}>
            <span aria-hidden="true">‹</span>
            {backLabel}
          </button>
        )}
        <span className="haru-workbench-navstack-title">{current.title}</span>
        <span className="haru-workbench-navstack-depth" aria-hidden="true">
          {current.id}
        </span>
      </div>
      <div className="haru-workbench-navstack-body">
        {renderEntry ? renderEntry(current) : children}
      </div>
    </div>
  );
}
