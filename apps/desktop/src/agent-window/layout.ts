import { useEffect, useState, useSyncExternalStore } from 'react';

/** Below this width the workspace switches to the narrow (phone) layout. */
export const COLLAPSE_BREAKPOINT = 720;

export function useNarrowRail(): boolean {
  const [narrow, setNarrow] = useState(() =>
    typeof window !== 'undefined' ? window.innerWidth < COLLAPSE_BREAKPOINT : false,
  );
  useEffect(() => {
    const onResize = () => setNarrow(window.innerWidth < COLLAPSE_BREAKPOINT);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);
  return narrow;
}

/** Ids shared between the chrome toggle and the workspace it controls. */
export const RAIL_TOGGLE_ID = 'haru-agent-rail-toggle';
export const RAIL_PAGE_ID = 'haru-agent-rail-page';

/**
 * Full-screen rail page state (narrow layouts only).
 *
 * The chrome toggle and the workspace are siblings, so this lives in a tiny
 * external store instead of React context: both read it with
 * useSyncExternalStore and stay in step without widening the agent store with
 * a purely presentational flag.
 */
let railPageOpen = false;
let railPageRestoreFocus = false;
const railPageListeners = new Set<() => void>();

function emitRailPage(): void {
  for (const listener of [...railPageListeners]) listener();
}

function subscribeRailPage(listener: () => void): () => void {
  railPageListeners.add(listener);
  return () => railPageListeners.delete(listener);
}

/**
 * Open or close the page. `restoreFocus` hands focus back to the chrome
 * toggle on close (toggle/Esc); a close caused by navigating leaves focus in
 * the content instead.
 */
export function setRailPageOpen(
  open: boolean,
  options: { restoreFocus?: boolean } = {},
): void {
  const restoreFocus = options.restoreFocus ?? false;
  if (railPageOpen === open) {
    if (!open && restoreFocus) railPageRestoreFocus = true;
    return;
  }
  railPageOpen = open;
  railPageRestoreFocus = !open && restoreFocus;
  emitRailPage();
}

export function openRailPage(): void {
  setRailPageOpen(true);
}

export function closeRailPage(): void {
  setRailPageOpen(false);
}

export function toggleRailPage(): void {
  setRailPageOpen(!railPageOpen, { restoreFocus: railPageOpen });
}

/** Read once whether the last close should hand focus back to the toggle. */
export function consumeRailPageRestoreFocus(): boolean {
  const value = railPageRestoreFocus;
  railPageRestoreFocus = false;
  return value;
}

export function useRailPageOpen(): boolean {
  return useSyncExternalStore(
    subscribeRailPage,
    () => railPageOpen,
    () => false,
  );
}

/**
 * True only for a mouse/trackpad that can hover. Hover-peek is a desktop
 * affordance: on a touch or coarse pointer it must never slide the rail in.
 */
export function useFinePointer(): boolean {
  const [fine, setFine] = useState(() =>
    typeof window === 'undefined' || typeof window.matchMedia !== 'function'
      ? true
      : window.matchMedia('(hover: hover) and (pointer: fine)').matches,
  );
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return;
    const query = window.matchMedia('(hover: hover) and (pointer: fine)');
    const onChange = () => setFine(query.matches);
    onChange();
    query.addEventListener?.('change', onChange);
    return () => query.removeEventListener?.('change', onChange);
  }, []);
  return fine;
}
