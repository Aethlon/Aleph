// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type { ConversationItem } from '../conversations/useConversations';
import CheckpointsPanel from './CheckpointsPanel';

const api = vi.hoisted(() => ({
  harnessCheckpointList: vi.fn(),
  harnessCheckpointRestore: vi.fn(),
  harnessCheckpointCreate: vi.fn(),
}));
vi.mock('../../lib/api/checkpoints', () => api);

const original = { id: 'a', label: 'Initial', changed_files: 1, created_at_ms: Date.now() };
const conversation = { threadId: 'thread', running: false } as ConversationItem;
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.resetAllMocks();
});

it('requires confirmation for restore and undo, using only the returned safety ID', async () => {
  const safety = { ...original, id: 'b', label: 'Before restoring "Initial"' };
  api.harnessCheckpointList.mockResolvedValueOnce([original]).mockResolvedValue([safety, original]);
  api.harnessCheckpointRestore.mockResolvedValue({ pre_restore_checkpoint_id: 'b', restored: 1, removed: 0 });
  const confirm = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValue(true);
  const restored = vi.fn();
  render(<CheckpointsPanel conversation={conversation} worktree={null} onRestored={restored} />);
  const restore = await screen.findByText('Restore');
  expect(screen.getByText(/1 file changed/)).toBeTruthy();
  fireEvent.click(restore);
  expect(confirm).toHaveBeenCalledWith(expect.stringContaining('shared project checkout'));
  expect(api.harnessCheckpointRestore).not.toHaveBeenCalled();
  fireEvent.click(restore);
  fireEvent.click(await screen.findByText('Undo'));
  expect(confirm).toHaveBeenCalledTimes(3);
  expect(api.harnessCheckpointRestore.mock.calls).toEqual([['a'], ['b']]);
  await vi.waitFor(() => expect(restored).toHaveBeenCalledTimes(2));
});

it('blocks keyboard creation and restore while running', async () => {
  api.harnessCheckpointList.mockResolvedValue([original]);
  render(<CheckpointsPanel conversation={{ ...conversation, running: true }} worktree={null} onRestored={vi.fn()} />);
  expect((await screen.findByText('Restore') as HTMLButtonElement).disabled).toBe(true);
  fireEvent.keyDown(screen.getByLabelText('Checkpoint label'), { key: 'Enter' });
  expect(api.harnessCheckpointCreate).not.toHaveBeenCalled();
});
