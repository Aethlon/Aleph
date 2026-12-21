/**
 * Session rewind - confirmation before destruction, and honest errors.
 *
 * `harness_revert` overwrites files. Two things have to hold: it is only ever
 * reached through an explicit confirmation that names the files, and its
 * failure modes are distinguished — "this session never wrote a file" is not a
 * crash, while an unknown failure is a real error and must say so.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const h = vi.hoisted(() => ({
  harnessRevert: vi.fn(),
  harnessProjectThread: vi.fn(),
  forceRefreshGit: vi.fn(),
  loadDirectoryTree: vi.fn(),
  addNotification: vi.fn(),
  state: {
    currentDir: 'C:/proj',
    forceRefreshGit: undefined as unknown,
    loadDirectoryTree: undefined as unknown,
    addNotification: undefined as unknown,
  },
}));

vi.mock('../../../lib/api/dap', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../lib/api/dap')>()),
  harnessRevert: h.harnessRevert,
}));

vi.mock('../../../lib/api/harness', () => ({ harnessProjectThread: h.harnessProjectThread }));

vi.mock('../../../store', () => ({
  useStore: (selector: (s: typeof h.state) => unknown) => selector(h.state),
}));

import SessionRewind from '../SessionRewind';

const DIR = 'C:/proj';
const SESSION = 'sess-42';

function thread(files = [{ path: 'src/billing.ts', action: 'edit' }]) {
  return [
    {
      task_seq: 1,
      session_id: SESSION,
      goal: 'Fix the invoice total',
      status: 'done',
      started_at_ms: 1,
      ended_at_ms: 2,
      turns_used: 4,
      summary: null,
      continuity_summary: null,
      files_changed: files,
      messages: [],
    },
  ];
}

beforeEach(() => {
  h.harnessRevert.mockReset().mockResolvedValue({ restored: 1 });
  h.harnessProjectThread.mockReset().mockResolvedValue(thread());
  h.forceRefreshGit = vi.fn();
  h.loadDirectoryTree = vi.fn().mockResolvedValue(undefined);
  h.addNotification = vi.fn();
  h.state.forceRefreshGit = h.forceRefreshGit;
  h.state.loadDirectoryTree = h.loadDirectoryTree;
  h.state.addNotification = h.addNotification;
});

describe('SessionRewind - confirmation', () => {
  it('states the narrow scope before offering the button', () => {
    render(<SessionRewind dir={DIR} sessionId={SESSION} sessionTitle="Fix the invoice total" />);
    expect(screen.getByText(/Restores the content of files Haru wrote during this session/)).toBeInTheDocument();
    // The honest caveats are up front, not buried in a tooltip.
    expect(screen.getByText(/the conversation, the task list, git state, and your own/)).toBeInTheDocument();
    expect(screen.getByText(/files the agent created are not deleted/)).toBeInTheDocument();
    expect(h.harnessRevert).not.toHaveBeenCalled();
  });

  it('does not fire until the user confirms, and only after naming the files', async () => {
    const user = userEvent.setup();
    const onRewound = vi.fn();
    render(<SessionRewind dir={DIR} sessionId={SESSION} onRewound={onRewound} />);
    await user.click(screen.getByTitle('See what would be restored'));
    expect(await screen.findByText('src/billing.ts')).toBeInTheDocument();
    expect(screen.getByText(/This will overwrite 1 file with the content they had before/)).toBeInTheDocument();
    expect(h.harnessRevert).not.toHaveBeenCalled();
    await user.click(screen.getByTitle('Restore the pre-edit content of these files'));
    await waitFor(() => {
      expect(h.harnessRevert).toHaveBeenCalledWith(DIR, SESSION);
    });
    expect(onRewound).toHaveBeenCalledWith(1);
  });

  it('cancels without touching anything', async () => {
    const user = userEvent.setup();
    render(<SessionRewind dir={DIR} sessionId={SESSION} />);
    await user.click(screen.getByTitle('See what would be restored'));
    await screen.findByText('src/billing.ts');
    await user.click(screen.getByTitle('Cancel the rewind'));
    expect(screen.queryByText('src/billing.ts')).not.toBeInTheDocument();
    expect(h.harnessRevert).not.toHaveBeenCalled();
  });

  it('says so when the session changed no files, and disables the button', async () => {
    const user = userEvent.setup();
    h.harnessProjectThread.mockResolvedValue(thread([]));
    render(<SessionRewind dir={DIR} sessionId={SESSION} />);
    await user.click(screen.getByTitle('See what would be restored'));
    expect(
      await screen.findByText('This session did not record any file changes, so there is nothing to restore.'),
    ).toBeInTheDocument();
    expect(screen.getByTitle('Restore the pre-edit content of these files')).toBeDisabled();
  });

  it('reports the restored count and tells the user to reload open editors', async () => {
    const user = userEvent.setup();
    h.harnessRevert.mockResolvedValue({ restored: 3 });
    render(<SessionRewind dir={DIR} sessionId={SESSION} />);
    await user.click(screen.getByTitle('See what would be restored'));
    await screen.findByText('src/billing.ts');
    await user.click(screen.getByTitle('Restore the pre-edit content of these files'));
    expect(await screen.findByText(/Restored 3 files to their pre-agent content/)).toBeInTheDocument();
    expect(h.forceRefreshGit).toHaveBeenCalled();
    expect(h.addNotification).toHaveBeenCalledWith(
      'Restored 3 files to their pre-agent content.',
      'success',
    );
  });

  it('says plainly when the restore was a no-op', async () => {
    const user = userEvent.setup();
    h.harnessRevert.mockResolvedValue({ restored: 0 });
    render(<SessionRewind dir={DIR} sessionId={SESSION} />);
    await user.click(screen.getByTitle('See what would be restored'));
    await screen.findByText('src/billing.ts');
    await user.click(screen.getByTitle('Restore the pre-edit content of these files'));
    expect(await screen.findByText(/No snapshot was written for this session/)).toBeInTheDocument();
  });
});

describe('SessionRewind - every command failure renders a real error state', () => {
  it('treats a missing snapshot index as an explanation, not a red failure', async () => {
    const user = userEvent.setup();
    h.harnessRevert.mockRejectedValue(
      new Error('no revert index for session sess-42: The system cannot find the file specified.'),
    );
    render(<SessionRewind dir={DIR} sessionId={SESSION} />);
    await user.click(screen.getByTitle('See what would be restored'));
    await screen.findByText('src/billing.ts');
    await user.click(screen.getByTitle('Restore the pre-edit content of these files'));
    expect(
      await screen.findByText(/This session has no file snapshots, so there is nothing to rewind/),
    ).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('surfaces an unknown revert failure as a real error with the detail', async () => {
    const user = userEvent.setup();
    h.harnessRevert.mockRejectedValue(new Error('harness_revert join failed: task panicked'));
    render(<SessionRewind dir={DIR} sessionId={SESSION} />);
    await user.click(screen.getByTitle('See what would be restored'));
    await screen.findByText('src/billing.ts');
    await user.click(screen.getByTitle('Restore the pre-edit content of these files'));
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Could not rewind this session.');
    expect(alert).toHaveTextContent('harness_revert join failed: task panicked');
  });

  it('surfaces a failed file-list read and refuses to rewind blind', async () => {
    const user = userEvent.setup();
    h.harnessProjectThread.mockRejectedValue(new Error('harness_project_thread join failed'));
    render(<SessionRewind dir={DIR} sessionId={SESSION} />);
    await user.click(screen.getByTitle('See what would be restored'));
    expect(await screen.findByText('Could not load the file list for this session.')).toBeInTheDocument();
    expect(screen.getByText(/harness_project_thread join failed/)).toBeInTheDocument();
    // No preview means no informed consent, so the destructive button stays off.
    expect(screen.getByTitle('Restore the pre-edit content of these files')).toBeDisabled();
    expect(h.harnessRevert).not.toHaveBeenCalled();
  });
});
