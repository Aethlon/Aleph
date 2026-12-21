import { useLayoutEffect, useRef, type ReactNode } from 'react';
import type { HaruSurfaceName } from '../../../lib/surface';
import './surface-pane.css';

/**
 * One hosted surface pane inside a single document.
 *
 * Both surfaces stay mounted after the IDE has loaded, so Monaco buffers,
 * tabs, terminal PTYs and the ADE thread/draft/run survive switching.
 * `display:none` (from `surface-pane.css`) plus `inert` make the inactive tree
 * neither visible nor focusable; focus is restored to the last focused element
 * when a pane becomes active again, and a `resize` event lets Monaco, xterm and
 * the resizable panels re-measure after a hidden surface is shown.
 *
 * The IDE and the ADE are separate native windows, so production code does not
 * hide a whole surface with this; it remains the generic primitive for panes
 * inside one document.
 */
export interface SurfacePaneProps {
  surface: HaruSurfaceName;
  active: boolean;
  children: ReactNode;
}

export default function SurfacePane({ surface, active, children }: SurfacePaneProps) {
  const ref = useRef<HTMLDivElement>(null);
  const previousFocus = useRef<HTMLElement | null>(null);
  const wasActive = useRef(active);

  useLayoutEffect(() => {
    const pane = ref.current;
    if (!pane) return;
    // A pane that was never hidden is already laid out at its real size: the
    // first mount must not steal focus or storm the window with resize events.
    const becameActive = active && !wasActive.current;
    wasActive.current = active;

    if (!active) {
      const focused = document.activeElement;
      if (focused instanceof HTMLElement && pane.contains(focused)) {
        previousFocus.current = focused;
      }
      (pane as HTMLElement & { inert: boolean }).inert = true;
      pane.setAttribute('aria-hidden', 'true');
      return;
    }

    (pane as HTMLElement & { inert: boolean }).inert = false;
    pane.removeAttribute('aria-hidden');
    if (!becameActive) return;

    const frame = requestAnimationFrame(() => {
      const target = previousFocus.current;
      if (target?.isConnected && pane.contains(target)) target.focus({ preventScroll: true });
      else pane.focus({ preventScroll: true });
      // Monaco, xterm and the resizable panels all size themselves from the
      // real viewport after a hidden surface is shown again.
      window.dispatchEvent(new Event('resize'));
    });
    return () => cancelAnimationFrame(frame);
  }, [active]);

  return (
    <div
      ref={ref}
      className="haru-surface-pane"
      data-surface={surface}
      data-active={active ? 'true' : 'false'}
      tabIndex={-1}
    >
      {children}
    </div>
  );
}
