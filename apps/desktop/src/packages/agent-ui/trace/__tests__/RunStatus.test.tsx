import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import RunStatus, { RecoveryCountdown, type RunRecovery } from '../RunStatus';
import { resetCountdownTickerForTests } from '../useCountdown';

function recovery(over: Partial<RunRecovery> = {}): RunRecovery {
  return {
    sessionId: 's1',
    kind: 'provider',
    attempt: 1,
    maxAttempts: 3,
    ...over,
  };
}

function renderStatus(over: Partial<RunRecovery> = {}, stalled = false) {
  return render(<RunStatus recovery={recovery(over)} stalled={stalled} onStop={() => {}} />);
}

describe('RunStatus retry countdown', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    resetCountdownTickerForTests();
  });

  afterEach(() => {
    cleanup();
    resetCountdownTickerForTests();
    vi.useRealTimers();
  });

  it('shows the next attempt as a live countdown', () => {
    renderStatus({ waitUntil: Date.now() + 4_000 });
    expect(screen.getByText(/Retrying the model request · attempt 1 of 3 · next in 4s/)).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(1_000));
    expect(screen.getByText(/next in 3s/)).toBeInTheDocument();
    act(() => vi.advanceTimersByTime(2_000));
    expect(screen.getByText(/next in 1s/)).toBeInTheDocument();
  });

  it('clamps at Retrying now when the deadline passes', () => {
    renderStatus({ waitUntil: Date.now() + 1_000 });
    act(() => vi.advanceTimersByTime(1_000));
    expect(
      screen.getByText('Retrying the model request · attempt 1 of 3 · Retrying now'),
    ).toBeInTheDocument();
    expect(screen.queryByText(/next in 0s/)).toBeNull();
  });

  it('keeps the plain text when no waitUntil was reported', () => {
    const { container } = renderStatus();
    expect(screen.getByText('Retrying the model request · attempt 1 of 3')).toBeInTheDocument();
    expect(container.querySelector('.haw-run-status-wait')).toBeNull();
    // No deadline means no timer was started.
    expect(vi.getTimerCount()).toBe(0);
  });

  it('clears the shared timer once the last deadline passes', () => {
    renderStatus({ waitUntil: Date.now() + 2_000 });
    expect(vi.getTimerCount()).toBe(1);
    act(() => vi.advanceTimersByTime(2_000));
    expect(vi.getTimerCount()).toBe(0);
  });

  it('shares one interval between the status line and the compact countdown', () => {
    const deadline = Date.now() + 4_000;
    render(
      <>
        <RunStatus recovery={recovery({ waitUntil: deadline })} stalled={false} onStop={() => {}} />
        <RecoveryCountdown recovery={recovery({ waitUntil: deadline })} />
      </>,
    );
    expect(vi.getTimerCount()).toBe(1);
  });

  it('clears the shared timer on unmount', () => {
    const { unmount } = renderStatus({ waitUntil: Date.now() + 5_000 });
    expect(vi.getTimerCount()).toBe(1);
    unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('announces only the attempt change and the zero transition', () => {
    const { container } = renderStatus({ waitUntil: Date.now() + 3_000 });
    const live = () => container.querySelector('.haru-sr-only')?.textContent;
    expect(live()).toBe('Retrying the model request, attempt 1 of 3');
    act(() => vi.advanceTimersByTime(1_000));
    expect(live()).toBe('Retrying the model request, attempt 1 of 3');
    act(() => vi.advanceTimersByTime(1_000));
    expect(live()).toBe('Retrying the model request, attempt 1 of 3');
    act(() => vi.advanceTimersByTime(1_000));
    expect(live()).toBe('Retrying now');
  });

  it('stops counting once the recovery clears', () => {
    const { rerender } = renderStatus({ waitUntil: Date.now() + 5_000 });
    rerender(<RunStatus recovery={null} stalled={false} onStop={() => {}} />);
    expect(screen.getByText('Working')).toBeInTheDocument();
    expect(vi.getTimerCount()).toBe(0);
  });

  it('does not paint a stalled run as failed', () => {
    const { container } = renderStatus({}, true);
    expect(screen.getByText('No update in a while')).toBeInTheDocument();
    expect(container.querySelector('.haru-agent-bot')).toHaveAttribute('data-state', 'blocked');
  });

  it('renders the compact countdown beside a pill without a live region', () => {
    const { container } = render(<RecoveryCountdown recovery={recovery({ waitUntil: Date.now() + 4_000 })} />);
    expect(container.textContent).toBe('next in 4s');
    expect(container.querySelector('[aria-live]')).toBeNull();
    expect(container.querySelector('.haw-run-status-wait')?.getAttribute('aria-hidden')).toBe('true');
  });
});
