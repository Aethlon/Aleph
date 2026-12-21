import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { PlanReview } from '../PlanReview';
import type { ExecutionPlan } from '../../lib/agent/plan-store';

const plan: ExecutionPlan = {
  goal: 'Ship the plan',
  created_at: 1,
  steps: [
    {
      step_index: 0,
      description: 'Read the module',
      kind: 'Task',
      status: 'pending',
      dependencies: [],
      requirements: 'Open it',
    },
    {
      step_index: 1,
      description: 'Write the change',
      kind: 'Task',
      status: 'pending',
      dependencies: [0],
      requirements: 'Edit it',
    },
  ],
};

describe('PlanReview (editable)', () => {
  it('edits a step title and reports the new steps', () => {
    const onStepReorder = vi.fn();
    render(
      <PlanReview
        plan={plan}
        editable
        onApprove={() => {}}
        onRevise={() => {}}
        onCancel={() => {}}
        onStepReorder={onStepReorder}
      />,
    );
    fireEvent.change(screen.getByLabelText('Step 1 title'), {
      target: { value: 'Read the whole module' },
    });
    expect(onStepReorder).toHaveBeenLastCalledWith([
      expect.objectContaining({ description: 'Read the whole module' }),
      expect.objectContaining({ description: 'Write the change' }),
    ]);
  });

  it('adds and removes steps', () => {
    const onStepReorder = vi.fn();
    render(
      <PlanReview
        plan={plan}
        editable
        onApprove={() => {}}
        onRevise={() => {}}
        onCancel={() => {}}
        onStepReorder={onStepReorder}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: '+ Add step' }));
    expect(onStepReorder).toHaveBeenLastCalledWith(
      expect.arrayContaining([expect.objectContaining({ description: 'New step' })]),
    );
    fireEvent.click(screen.getByRole('button', { name: 'Remove step 1' }));
    expect(onStepReorder).toHaveBeenLastCalledWith([
      expect.objectContaining({ description: 'Write the change' }),
      expect.objectContaining({ description: 'New step' }),
    ]);
  });

  it('approves with the edited steps', () => {
    const onApprove = vi.fn();
    render(
      <PlanReview
        plan={plan}
        editable
        onApprove={onApprove}
        onRevise={() => {}}
        onCancel={() => {}}
      />,
    );
    fireEvent.change(screen.getByLabelText('Step 1 title'), {
      target: { value: 'Only step' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save & Approve' }));
    expect(onApprove).toHaveBeenCalledWith(
      expect.objectContaining({
        steps: expect.arrayContaining([expect.objectContaining({ description: 'Only step' })]),
      }),
    );
  });

  it('uses the revise label in edit mode', () => {
    render(
      <PlanReview plan={plan} editable onApprove={() => {}} onRevise={() => {}} onCancel={() => {}} />,
    );
    expect(screen.getByRole('button', { name: 'Revise with Haru' })).toBeInTheDocument();
  });
});
