import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, act } from '@testing-library/react';
import TerminalPanel from '../TerminalPanel';
import { SurfaceSwitchProvider } from '../../../lib/surfaceContext';

const api = vi.hoisted(() => ({
  list: vi.fn(),
  cancel: vi.fn(),
}));

vi.mock('../../../lib/api/shellJobs', () => ({
  shellJobList: () => api.list(),
  shellJobCancel: (id: string) => api.cancel(id),
}));

vi.mock('../../../features/terminal/TerminalInstance', () => ({
  TerminalInstance: () => <div data-testid="terminal" />,
}));

const running = {
  job_id: 'sh_123',
  command: 'npm run dev',
  pid: 4242,
  log_path: 'C:/project/.haru/command-logs/sh_123.log',
  status: 'running',
  approval: 'auto',
  timeout_secs: 900,
  started_at: 1,
  ended_at: null,
  exit_code: null,
};

describe('TerminalPanel background jobs', () => {
  beforeEach(() => {
    api.list.mockReset();
    api.cancel.mockReset();
    api.list.mockResolvedValue([running]);
    api.cancel.mockResolvedValue({ ...running, status: 'cancelled' });
  });

  it('shows the job id, timeout, approval and a real cancel action', async () => {
    render(<TerminalPanel entries={[]} root="C:/project" />);

    expect(await screen.findByText('Background jobs')).toBeInTheDocument();
    expect(screen.getByText('npm run dev')).toBeInTheDocument();
    expect(screen.getByText(/900s timeout/)).toBeInTheDocument();
    expect(screen.getByText(/auto/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /Cancel/ }));
    await waitFor(() => expect(api.cancel).toHaveBeenCalledWith('sh_123'));
  });

  it('keeps finished jobs behind a one-line toggle', async () => {
    api.list.mockResolvedValue([
      { ...running, status: 'timed_out', ended_at: 2, exit_code: null },
    ]);
    render(<TerminalPanel entries={[]} root="C:/project" />);

    // Default state stays compact: no row until the toggle is opened.
    expect(await screen.findByRole('button', { name: /1 finished job/ })).toBeInTheDocument();
    expect(screen.queryByText('Timed out')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Cancel/ })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /1 finished job/ }));
    expect(await screen.findByText('Timed out')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Cancel/ })).not.toBeInTheDocument();
  });

  it('suspends job polling while the ADE surface is hidden', async () => {
    vi.useFakeTimers();
    try {
      const switchTo = async () => true;
      const { rerender } = render(
        <SurfaceSwitchProvider value={{ surface: 'ide', switchTo }}>
          <TerminalPanel entries={[]} root="C:/project" />
        </SurfaceSwitchProvider>,
      );
      await act(async () => { await Promise.resolve(); });
      expect(api.list).toHaveBeenCalledTimes(1);

      await act(async () => { vi.advanceTimersByTime(10_000); });
      expect(api.list).toHaveBeenCalledTimes(1);

      rerender(
        <SurfaceSwitchProvider value={{ surface: 'agent', switchTo }}>
          <TerminalPanel entries={[]} root="C:/project" />
        </SurfaceSwitchProvider>,
      );
      await act(async () => { await Promise.resolve(); });
      expect(api.list).toHaveBeenCalledTimes(2);

      await act(async () => { vi.advanceTimersByTime(2500); });
      expect(api.list).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });
});
