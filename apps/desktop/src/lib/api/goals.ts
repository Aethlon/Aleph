import { invoke } from '../transport';

export interface ThreadGoal {
  thread_id: string;
  goal: string;
  definition_of_done: string[];
  constraints: string[];
  side_notes: string[];
  updated_at_ms: number;
}

export async function harnessThreadGoalGet(threadId: string): Promise<ThreadGoal | null> {
  return invoke<ThreadGoal | null>('harness_thread_goal_get', { threadId });
}

export async function harnessThreadGoalSet(opts: {
  threadId: string;
  goal: string;
  definitionOfDone?: string[];
  constraints?: string[];
  sideNotes?: string[];
}): Promise<ThreadGoal> {
  return invoke<ThreadGoal>('harness_thread_goal_set', {
    threadId: opts.threadId,
    goal: opts.goal,
    definitionOfDone: opts.definitionOfDone ?? [],
    constraints: opts.constraints ?? [],
    sideNotes: opts.sideNotes ?? [],
  });
}
