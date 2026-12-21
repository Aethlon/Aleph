import type { ExecutionPlan, PlanStep } from '../../lib/agent/plan-store';
import type { PlanflowTaskEntry } from '../../lib/api/planflow';

/**
 * Bridge between the planflow task list (task.md) and PlanReview's
 * ExecutionPlan. PlanReview owns reordering/editing; this file owns the
 * index/dependency translation so a drag cannot silently break the plan.
 */

function stepStatus(status: string): PlanStep['status'] {
  if (status === 'done') return 'done';
  if (status === 'running') return 'running';
  if (status === 'failed') return 'failed';
  return 'pending';
}

export function tasksToPlan(tasks: PlanflowTaskEntry[], goal: string): ExecutionPlan {
  const steps: PlanStep[] = tasks.length
    ? tasks.map((task, index) => ({
        step_index: index,
        description: task.title,
        kind: 'Task',
        status: stepStatus(task.status),
        dependencies: task.depends
          .map((dependsOn) => dependsOn - 1)
          .filter((dependsOn) => dependsOn >= 0 && dependsOn < tasks.length && dependsOn !== index),
        requirements: task.requirements,
      }))
    : [
        {
          step_index: 0,
          description: goal || 'Define the first step',
          kind: 'Task',
          status: 'pending',
          dependencies: [],
          requirements: '',
        },
      ];
  return { goal: goal || 'Plan', steps, created_at: Date.now() };
}

export function planToTasks(plan: ExecutionPlan): PlanflowTaskEntry[] {
  return plan.steps.map((step, index) => ({
    index: index + 1,
    title: step.description.trim() || `Step ${index + 1}`,
    status: step.status,
    requirements: step.requirements?.trim() ?? '',
    depends: step.dependencies
      .map((dependsOn) => dependsOn + 1)
      .filter((dependsOn) => dependsOn >= 1 && dependsOn <= plan.steps.length && dependsOn !== index + 1),
  }));
}

/** Assign fresh step indices after a reorder and carry dependencies with them. */
export function normalizePlanSteps(steps: PlanStep[]): PlanStep[] {
  const oldToNew = new Map<number, number>();
  steps.forEach((step, index) => oldToNew.set(step.step_index, index));
  return steps.map((step, index) => ({
    ...step,
    step_index: index,
    dependencies: step.dependencies
      .map((dependsOn) => oldToNew.get(dependsOn))
      .filter((dependsOn): dependsOn is number => dependsOn !== undefined && dependsOn !== index),
  }));
}

export function planToPrompt(plan: ExecutionPlan): string {
  const lines = plan.steps.map((step, index) => {
    const requirements = step.requirements
      ?.split('\n')
      .map((line) => line.trim())
      .filter(Boolean)
      .map((line) => `   - ${line}`)
      .join('\n');
    return `${index + 1}. ${step.description}${requirements ? `\n${requirements}` : ''}`;
  });
  return `Revise the plan below, then wait for approval before writing files.\n\nGoal: ${plan.goal}\n\n${lines.join('\n')}\n`;
}
