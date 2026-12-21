import { invoke } from '../transport';

export type TodoStatus = 'pending' | 'in_progress' | 'completed' | 'cancelled';

export interface TodoItem {
  id: string;
  content: string;
  status: TodoStatus;
}

/** Current live checklist for one session (empty when none exists). */
export async function todoList(dir: string, sessionId: string): Promise<TodoItem[]> {
  return invoke<TodoItem[]>('todo_list', { dir, sessionId });
}
