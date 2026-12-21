import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import PlanEditor from '../PlanEditor';
import type { ConversationItem } from '../../conversations/useConversations';

const listTasks = vi.fn();
const saveTasks = vi.fn();
const approve = vi.fn();
const reject = vi.fn();

vi.mock('../../../lib/api/planflow', () => ({
  planflowListTasks: (...args: unknown[]) => listTasks(...args),
  planflowSaveTasks: (...args: unknown[]) => saveTasks(...args),
}));
vi.mock('../../../lib/api/harness', () => ({
  harnessApprovePlan: (...args: unknown[]) => approve(...args),
  harnessRejectPlan: (...args: unknown[]) => reject(...args),
}));

const conversation: ConversationItem = {
  sessionId: 's1',
  threadId: 't1',
  sessionIds: ['s1'],
  dir: 'C:/project',
  title: 'Ship the plan',
  status: 'running',
  startedAtMs: 1,
  running: true,
};

const tasks = [
  { index: 1, title: 'Read it', status: 'pending', requirements: 'open', depends: [] },
  { index: 2, title: 'Change it', status: 'pending', requirements: 'edit', depends: [1] },
];

function setup() {
  listTasks.mockResolvedValue(tasks);
  saveTasks.mockResolvedValue(tasks);
  approve.mockResolvedValue(undefined);
  reject.mockResolvedValue(undefined);
  const onClose = vi.fn();
  const onSeed = vi.fn();
  const onApproved = vi.fn();
  render(
    <PlanEditor
      conversation={conversation}
      sessionId="s1"
      onClose={onClose}
      onSeed={onSeed}
      onApproved={onApproved}
    />,
  );
  return { onClose, onSeed, onApproved };
}

describe('PlanEditor', () => {
  it('loads tasks, saves edits and approves the harness gate', async () => {
    const { onApproved, onClose } = setup();
    expect(await screen.findByRole('heading', { name: 'Edit Plan' })).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('Step 1 title'), { target: { value: 'Read everything' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save & Approve' }));
    await waitFor(() => expect(saveTasks).toHaveBeenCalled());
    expect(saveTasks.mock.calls[0][1]).toBe('Ship the plan');
    expect(saveTasks.mock.calls[0][2][0].title).toBe('Read everything');
    await waitFor(() => expect(approve).toHaveBeenCalledWith('s1'));
    expect(onApproved).toHaveBeenCalled();
    expect(onClose).toHaveBeenCalled();
  });

  it('rejects the gate and seeds a revision prompt', async () => {
    const { onSeed, onClose } = setup();
    await screen.findByRole('heading', { name: 'Edit Plan' });
    fireEvent.click(screen.getByRole('button', { name: 'Revise with Haru' }));
    await waitFor(() => expect(reject).toHaveBeenCalledWith('s1'));
    expect(onSeed).toHaveBeenCalledWith(expect.stringContaining('Goal: Ship the plan'));
    expect(onClose).toHaveBeenCalled();
  });

  it('saves and approves once even when the button is clicked twice', async () => {
    let releaseApprove: () => void = () => {};
    approve.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          releaseApprove = resolve;
        }),
    );
    setup();
    await screen.findByRole('heading', { name: 'Edit Plan' });
    const button = screen.getByRole('button', { name: 'Save & Approve' });
    fireEvent.click(button);
    fireEvent.click(button);
    await waitFor(() => expect(approve).toHaveBeenCalledTimes(1));
    releaseApprove();
  });
});
