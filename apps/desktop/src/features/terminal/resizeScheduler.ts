/**
 * Coalesces resize notifications into at most one fit per animation frame.
 *
 * The terminal used to call `fitAddon.fit()` directly inside its
 * `ResizeObserver` callback. `fit()` writes layout (canvas size, scroll
 * dimensions), so the write could re-trigger the observer in the same delivery
 * cycle and the browser logged the classic
 * `ResizeObserver loop completed with undelivered notifications` warning.
 *
 * Moving the write to `requestAnimationFrame` breaks that cycle: the observer
 * callback only records the latest box, and the frame callback performs the
 * layout write after the observer's delivery has finished.
 *
 * Two more guards keep a resize storm from becoming a fit storm:
 *  - a zero/negative box (a hidden pane, a collapsed dock) is ignored for
 *    fitting, and resets the remembered size so becoming visible again always
 *    schedules one fit even at the same dimensions;
 *  - an unchanged box is ignored, so observing both the terminal host and its
 *    parent (which report the same geometry) only fits once.
 */
export interface FitScheduler {
  /** Record a new observed box. Schedules a fit when it is usable and new. */
  schedule(width: number, height: number): void;
  /** Stop the pending frame and ignore every later notification. */
  cancel(): void;
}

export interface FitSchedulerClock {
  request(callback: () => void): number;
  cancel(id: number): void;
}

const defaultClock: FitSchedulerClock = {
  request: (callback) => requestAnimationFrame(callback),
  cancel: (id) => cancelAnimationFrame(id),
};

export function createFitScheduler(
  fit: () => void,
  clock: FitSchedulerClock = defaultClock,
): FitScheduler {
  let frame: number | null = null;
  let lastWidth = -1;
  let lastHeight = -1;
  let disposed = false;

  return {
    schedule(width, height) {
      if (disposed) return;
      if (!(width >= 2) || !(height >= 2)) {
        // Hidden or collapsed: never fit there, and forget the old size so a
        // later reveal at the same size is treated as a fresh geometry.
        lastWidth = -1;
        lastHeight = -1;
        return;
      }
      if (width === lastWidth && height === lastHeight) return;
      lastWidth = width;
      lastHeight = height;
      if (frame !== null) return;
      frame = clock.request(() => {
        frame = null;
        if (!disposed) fit();
      });
    },
    cancel() {
      disposed = true;
      if (frame !== null) {
        clock.cancel(frame);
        frame = null;
      }
    },
  };
}
