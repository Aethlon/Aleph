import { invoke } from '../transport';

/** One row of the project's task.md queue (backend planflow::artifacts::TaskEntry). */
export interface PlanflowTaskEntry {
  index: number;
  title: string;
  status: string;
  requirements: string;
  depends: number[];
}

/** Every queued task for a project, oldest first. */
export async function planflowListTasks(dir: string): Promise<PlanflowTaskEntry[]> {
  return invoke<PlanflowTaskEntry[]>('planflow_list_tasks', { dir });
}

/** Append a task to the queue. Returns the updated list. */
export async function planflowQueueTask(
  dir: string,
  title: string,
  requirements: string,
  depends?: number[] | null,
): Promise<PlanflowTaskEntry[]> {
  return invoke<PlanflowTaskEntry[]>('planflow_queue_task', {
    dir,
    title,
    requirements,
    depends: depends ?? null,
  });
}

/** Flip a task to `running` by index. Returns the updated list. */
export async function planflowStartTask(dir: string, index: number): Promise<PlanflowTaskEntry[]> {
  return invoke<PlanflowTaskEntry[]>('planflow_start_task', { dir, index });
}

/** Flip a task to `done` by index. Returns the updated list. */
export async function planflowMarkTaskDone(dir: string, index: number): Promise<PlanflowTaskEntry[]> {
  return invoke<PlanflowTaskEntry[]>('planflow_mark_task_done', { dir, index });
}

/** Persist an edited or reordered plan back to task.md. */
export async function planflowSaveTasks(
  dir: string,
  goal: string,
  tasks: PlanflowTaskEntry[],
): Promise<PlanflowTaskEntry[]> {
  return invoke<PlanflowTaskEntry[]>('planflow_save_tasks', { dir, goal, tasks });
}
