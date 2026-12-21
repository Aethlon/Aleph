import { useMemo } from 'react';
import type { ExecutionPlan } from '../../lib/agent/plan-store';
import { ProgressTracker, type ProgressStep } from '../../packages/ui/primitives/ProgressTracker';
import '../right/workspace-artifacts.css';

export default function PlanProgress({ plan }: { plan: ExecutionPlan }) {
  const steps = useMemo<ProgressStep[]>(
    () =>
      plan.steps.map((step) => ({
        id: String(step.step_index),
        label: step.description,
        done: step.status === 'done',
      })),
    [plan.steps],
  );

  return (
    <section className="haw-plan-progress" aria-label="Plan progress">
      <ProgressTracker title={plan.goal || 'Plan progress'} steps={steps} />
    </section>
  );
}
