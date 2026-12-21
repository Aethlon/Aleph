import { describe, expect, it, vi } from 'vitest';
import { harnessWorktreeCreate } from '../../../lib/api/worktree';
import { createSessionWorktree, describeWorktreeFailure } from '../worktreeLaunch';

vi.mock('../../../lib/api/worktree', () => ({
  harnessWorktreeCreate: vi.fn(),
}));

const mockedCreate = vi.mocked(harnessWorktreeCreate);

describe('createSessionWorktree', () => {
  it('does nothing when isolation is off', async () => {
    const result = await createSessionWorktree('thread-1', 'C:/work', false);
    expect(result).toEqual({ status: 'off' });
    expect(mockedCreate).not.toHaveBeenCalled();
  });

  it('reports the checkout created for the thread', async () => {
    mockedCreate.mockResolvedValue({
      thread_id: 'thread-1',
      project_dir: 'C:/work',
      worktree_dir: 'C:/data/worktrees/thread-1',
      branch: 'haru/thread-1',
      base_ref: 'main',
      base_sha: 'abc',
      created_at_ms: 1,
      exists: true,
    });

    const result = await createSessionWorktree('thread-1', 'C:/work', true, 'main');
    expect(result).toEqual({
      status: 'created',
      worktree: 'C:/data/worktrees/thread-1',
      branch: 'haru/thread-1',
    });
    expect(mockedCreate).toHaveBeenCalledWith('thread-1', 'C:/work', 'main');
  });

  it('returns a failure instead of falling back to the project checkout', async () => {
    mockedCreate.mockImplementation(() => {
      throw new Error('fatal: not a git repository');
    });

    const result = await createSessionWorktree('thread-1', 'C:/work', true);
    expect(result).toEqual({
      status: 'failed',
      message: 'fatal: not a git repository',
    });
  });
});

describe('describeWorktreeFailure', () => {
  it('collapses whitespace and bounds long git output', () => {
    const message = describeWorktreeFailure(`fatal:  ${'x'.repeat(400)}`);
    expect(message.startsWith('fatal: x')).toBe(true);
    expect(message.length).toBeLessThanOrEqual(220);
  });

  it('keeps a usable sentence for empty errors', () => {
    expect(describeWorktreeFailure(undefined)).toBe('Git did not return a reason.');
  });
});
