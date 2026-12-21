// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import PlanApprovalCard from '../PlanApprovalCard';
import type { ExecutionPlan } from '../../../lib/agent/plan-store';

const samplePlan: ExecutionPlan = {
  goal: 'Redesign browser top bar UI',
  steps: [
    {
      step_index: 1,
      description: 'Inspect BrowserPanel controls',
      kind: 'ReadFile',
      status: 'pending',
      dependencies: [],
    },
    {
      step_index: 2,
      description: 'Build preview card under .haru/components',
      kind: 'CreateFile',
      status: 'pending',
      dependencies: [1],
    },
  ],
  created_at: 1,
};

describe('PlanApprovalCard', () => {
  it('renders plan goal, steps, and triggers approve/edit/reject cleanly', async () => {
    const onApprove = vi.fn().mockResolvedValue(undefined);
    const onEdit = vi.fn();
    const onReject = vi.fn().mockResolvedValue(undefined);

    const { rerender } = render(
      <PlanApprovalCard
        pendingSessionId="sess-2"
        goal="Redesign browser top bar UI"
        plan={samplePlan}
        onApprove={onApprove}
        onEdit={onEdit}
        onReject={onReject}
      />,
    );

    expect(screen.getByText('Plan ready')).toBeTruthy();
    expect(screen.getByText('Redesign browser top bar UI')).toBeTruthy();
    expect(screen.getByText('Inspect BrowserPanel controls')).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Revise' }));
    expect(onEdit).toHaveBeenCalledTimes(1);

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Reject plan' }));
    });
    expect(onReject).toHaveBeenCalledTimes(1);

    await waitFor(() => {
      const btn = screen.getByRole('button', { name: /Approve plan/i }) as HTMLButtonElement;
      expect(btn.disabled).toBe(false);
    });

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /Approve plan/i }));
    });
    expect(onApprove).toHaveBeenCalledTimes(1);

    rerender(
      <PlanApprovalCard
        pendingSessionId={null}
        goal="Redesign browser top bar UI"
        plan={null}
        onApprove={onApprove}
        onEdit={onEdit}
        onReject={onReject}
      />,
    );
  });

  it('answers the gate once even when Approve is clicked twice', async () => {
    let release: () => void = () => {};
    const onApprove = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          release = resolve;
        }),
    );
    render(
      <PlanApprovalCard
        pendingSessionId="sess-3"
        goal="Ship it"
        plan={samplePlan}
        onApprove={onApprove}
        onEdit={vi.fn()}
        onReject={vi.fn()}
      />,
    );

    const approve = screen.getByRole('button', { name: /Approve plan/i });
    fireEvent.click(approve);
    fireEvent.click(approve);
    expect(onApprove).toHaveBeenCalledTimes(1);

    await act(async () => {
      release();
    });
  });
});
