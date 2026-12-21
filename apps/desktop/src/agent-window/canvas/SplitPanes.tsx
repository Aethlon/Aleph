import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from 'react';
import {
  clampSplitRatio,
  SPLIT_RATIO_DEFAULT,
  SPLIT_RATIO_MAX,
  SPLIT_RATIO_MIN,
  type SplitPane,
} from '../agentStore';

/**
 * SplitPanes - the two-pane frame for split conversations.
 *
 * The primary pane is always mounted (toggling split must not remount the
 * conversation the person is in). The divider is pointer-draggable and
 * keyboard-operable; during a drag it writes `flex-grow` straight to the two
 * pane elements and only commits the ratio to the store on pointer up, so a
 * 60 fps drag does not re-render two full conversation trees per frame.
 */

/** Below this container width the panes stack vertically (top/bottom). */
export const SPLIT_STACK_BREAKPOINT = 900;
const DIVIDER_SIZE = 9;

export interface SplitPanesProps {
  active: boolean;
  /** Primary share of the split, 0.3-0.7. */
  ratio: number;
  onRatioCommit: (ratio: number) => void;
  primary: ReactNode;
  secondary?: ReactNode;
  focused?: SplitPane | null;
  onFocusPane?: (pane: SplitPane) => void;
}

export default function SplitPanes({
  active,
  ratio,
  onRatioCommit,
  primary,
  secondary,
  focused,
  onFocusPane,
}: SplitPanesProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const primaryRef = useRef<HTMLDivElement>(null);
  const secondaryRef = useRef<HTMLDivElement>(null);
  const dividerRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{ pointerId: number; rect: DOMRect } | null>(null);
  const [{ stacked, minimum }, setBounds] = useState({ stacked: false, minimum: SPLIT_RATIO_MIN });

  // The stack decision follows the canvas width, not the window: the rail and
  // right dock can leave the split narrower than the window.
  useEffect(() => {
    if (!active) return;
    const element = containerRef.current;
    if (!element) return;
    const measure = () => {
      const width = element.clientWidth;
      // No layout (jsdom, hidden window): keep the horizontal default.
      if (!width) return;
      const vertical = width < SPLIT_STACK_BREAKPOINT;
      const available = (vertical ? element.clientHeight : width) - DIVIDER_SIZE;
      const floor = vertical ? 310 : 400;
      const min = available > 0 ? Math.min(0.5, Math.max(SPLIT_RATIO_MIN, floor / available)) : SPLIT_RATIO_MIN;
      setBounds((prev) => prev.stacked === vertical && prev.minimum === min
        ? prev : { stacked: vertical, minimum: min });
    };
    measure();
    if (typeof ResizeObserver === 'undefined') {
      window.addEventListener('resize', measure);
      return () => window.removeEventListener('resize', measure);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [active]);

  const maximum = Math.min(SPLIT_RATIO_MAX, 1 - minimum);
  const constrain = (value: number) => Math.min(maximum, Math.max(minimum, clampSplitRatio(value)));
  const displayed = constrain(ratio);
  const ratioFromPoint = (clientX: number, clientY: number, rect: DOMRect) => {
    const raw = stacked
      ? (clientY - rect.top) / (rect.height || 1)
      : (clientX - rect.left) / (rect.width || 1);
    return constrain(raw);
  };

  /** Direct DOM write while dragging - no React render, no layout thrash. */
  const applyLive = (next: number) => {
    if (primaryRef.current) primaryRef.current.style.flexGrow = String(next);
    if (secondaryRef.current) secondaryRef.current.style.flexGrow = String(1 - next);
  };

  const commit = (next: number) => {
    const clamped = constrain(next);
    applyLive(clamped);
    onRatioCommit(clamped);
  };

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || !active) return;
    const container = containerRef.current;
    if (!container) return;
    event.preventDefault();
    dividerRef.current?.setPointerCapture?.(event.pointerId);
    dragRef.current = { pointerId: event.pointerId, rect: container.getBoundingClientRect() };
    if (containerRef.current) containerRef.current.dataset.dragging = 'true';
  };

  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    applyLive(ratioFromPoint(event.clientX, event.clientY, drag.rect));
  };

  const endDrag = (event: PointerEvent<HTMLDivElement>, commitRatio: boolean) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    dragRef.current = null;
    if (containerRef.current) delete containerRef.current.dataset.dragging;
    if (commitRatio) commit(ratioFromPoint(event.clientX, event.clientY, drag.rect));
    else applyLive(displayed);
    try {
      if (dividerRef.current?.hasPointerCapture?.(event.pointerId)) {
        dividerRef.current.releasePointerCapture(event.pointerId);
      }
    } catch {
      // Capture may already be gone (pointercancel); nothing to release.
    }
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!active) return;
    const step = 0.02;
    let next: number | null = null;
    if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') next = displayed - step;
    else if (event.key === 'ArrowRight' || event.key === 'ArrowDown') next = displayed + step;
    else if (event.key === 'Home') next = SPLIT_RATIO_MIN;
    else if (event.key === 'End') next = SPLIT_RATIO_MAX;
    if (next === null) return;
    event.preventDefault();
    commit(next);
  };

  const focusPane = (pane: SplitPane) => onFocusPane?.(pane);

  return (
    <div
      ref={containerRef}
      className={`haw-split${active ? ' is-split' : ' is-single'}${active && stacked ? ' is-stacked' : ''}`}
    >
      <div
        ref={primaryRef}
        className="haw-split-pane"
        data-pane="primary"
        data-focused={focused === 'primary' || undefined}
        style={active ? { flexGrow: displayed } : undefined}
        onPointerDownCapture={() => focusPane('primary')}
        onFocusCapture={() => focusPane('primary')}
      >
        {primary}
      </div>
      {active && (
        <>
          <div
            ref={dividerRef}
            className="haw-split-divider"
            role="separator"
            tabIndex={0}
            aria-label="Resize split panes"
            aria-orientation={stacked ? 'horizontal' : 'vertical'}
            aria-valuemin={Math.round(minimum * 100)}
            aria-valuemax={Math.round(maximum * 100)}
            aria-valuenow={Math.round(displayed * 100)}
            aria-valuetext={`${Math.round(displayed * 100)} percent`}
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={(event) => endDrag(event, true)}
            onPointerCancel={(event) => endDrag(event, false)}
            onLostPointerCapture={(event) => endDrag(event, false)}
            onDoubleClick={() => commit(SPLIT_RATIO_DEFAULT)}
            onKeyDown={onKeyDown}
          >
            <span className="haw-split-divider-line" aria-hidden="true" />
          </div>
          <div
            ref={secondaryRef}
            className="haw-split-pane"
            data-pane="secondary"
            data-focused={focused === 'secondary' || undefined}
            style={{ flexGrow: 1 - displayed }}
            onPointerDownCapture={() => focusPane('secondary')}
            onFocusCapture={() => focusPane('secondary')}
          >
            {secondary}
          </div>
        </>
      )}
    </div>
  );
}
