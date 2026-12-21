import { describe, expect, it, vi } from 'vitest';
import { createFitScheduler, type FitSchedulerClock } from '../resizeScheduler';

/** A hand-driven clock: frames run only when the test says so. */
function manualClock() {
  const pending = new Map<number, () => void>();
  let next = 1;
  const clock: FitSchedulerClock = {
    request: vi.fn((callback: () => void) => {
      const id = next++;
      pending.set(id, callback);
      return id;
    }),
    cancel: vi.fn((id: number) => {
      pending.delete(id);
    }),
  };
  return {
    clock,
    pending,
    flush() {
      const callbacks = [...pending.values()];
      pending.clear();
      for (const callback of callbacks) callback();
    },
  };
}

describe('createFitScheduler', () => {
  it('coalesces a burst of resizes into one fit on the next frame', () => {
    const { clock, flush } = manualClock();
    const fit = vi.fn();
    const scheduler = createFitScheduler(fit, clock);

    scheduler.schedule(300, 200);
    scheduler.schedule(320, 200);
    scheduler.schedule(340, 210);

    expect(fit).not.toHaveBeenCalled();
    expect(clock.request).toHaveBeenCalledTimes(1);
    flush();
    expect(fit).toHaveBeenCalledTimes(1);
  });

  it('ignores zero-size boxes and refits after a reveal at the same size', () => {
    const { clock, flush } = manualClock();
    const fit = vi.fn();
    const scheduler = createFitScheduler(fit, clock);

    scheduler.schedule(0, 0);
    scheduler.schedule(300, 200);
    flush();
    expect(fit).toHaveBeenCalledTimes(1);

    // Hidden (display:none reports 0x0), then shown again at the same size.
    scheduler.schedule(0, 0);
    scheduler.schedule(300, 200);
    flush();
    expect(fit).toHaveBeenCalledTimes(2);
  });

  it('ignores an unchanged box (host and parent reporting the same geometry)', () => {
    const { clock, flush } = manualClock();
    const fit = vi.fn();
    const scheduler = createFitScheduler(fit, clock);

    scheduler.schedule(300, 200);
    flush();
    scheduler.schedule(300, 200);
    flush();

    expect(fit).toHaveBeenCalledTimes(1);
    expect(clock.request).toHaveBeenCalledTimes(1);
  });

  it('cancel stops a pending frame and every later notification', () => {
    const { clock, flush, pending } = manualClock();
    const fit = vi.fn();
    const scheduler = createFitScheduler(fit, clock);

    scheduler.schedule(300, 200);
    scheduler.cancel();

    expect(clock.cancel).toHaveBeenCalledTimes(1);
    expect(pending.size).toBe(0);
    flush();
    scheduler.schedule(400, 300);
    flush();
    expect(fit).not.toHaveBeenCalled();
  });
});
