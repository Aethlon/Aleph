import { describe, expect, it } from 'vitest';
import { normalizePlanSteps, planToPrompt, planToTasks, tasksToPlan } from '../planTasks';
import type { PlanflowTaskEntry } from '../../../lib/api/planflow';

const tasks: PlanflowTaskEntry[] = [
  { index: 1, title: 'Read the module', status: 'done', requirements: 'Open the file', depends: [] },
  { index: 2, title: 'Write the change', status: 'pending', requirements: 'Edit it', depends: [1] },
  { index: 3, title: 'Test it', status: 'pending', requirements: 'Run tests', depends: [2] },
];

describe('planTasks', () => {
  it('maps planflow tasks into PlanReview steps with 0-based dependencies', () => {
    const plan = tasksToPlan(tasks, 'Ship it');
    expect(plan.goal).toBe('Ship it');
    expect(plan.steps.map((step) => step.description)).toEqual([
      'Read the module',
      'Write the change',
      'Test it',
    ]);
    expect(plan.steps[0].status).toBe('done');
    expect(plan.steps[1].dependencies).toEqual([0]);
    expect(plan.steps[2].dependencies).toEqual([1]);
    expect(plan.steps[1].requirements).toBe('Edit it');
  });

  it('maps steps back to 1-based task dependencies', () => {
    const plan = tasksToPlan(tasks, 'Ship it');
    const roundTrip = planToTasks(plan);
    expect(roundTrip.map((task) => task.index)).toEqual([1, 2, 3]);
    expect(roundTrip[1].depends).toEqual([1]);
    expect(roundTrip[2].depends).toEqual([2]);
    expect(roundTrip[2].requirements).toBe('Run tests');
  });

  it('seeds a single editable step for an empty plan', () => {
    const plan = tasksToPlan([], 'Build the thing');
    expect(plan.steps).toHaveLength(1);
    expect(plan.steps[0].description).toBe('Build the thing');
    expect(plan.steps[0].requirements).toBe('');
  });

  it('remaps dependencies when steps are reordered', () => {
    const plan = tasksToPlan(tasks, 'Ship it');
    // Move the last step to the front: old indices 0,1,2 -> new 1,2,0.
    const reordered = [plan.steps[2], plan.steps[0], plan.steps[1]];
    const normalized = normalizePlanSteps(reordered);
    expect(normalized.map((step) => step.step_index)).toEqual([0, 1, 2]);
    expect(normalized[2].dependencies).toEqual([1]);
  });

  it('renders a revision prompt with requirements', () => {
    const prompt = planToPrompt(tasksToPlan(tasks, 'Ship it'));
    expect(prompt).toContain('Goal: Ship it');
    expect(prompt).toContain('1. Read the module');
    expect(prompt).toContain('- Run tests');
  });
});
