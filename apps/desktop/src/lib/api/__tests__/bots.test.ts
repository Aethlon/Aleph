import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  botCancelTask,
  botRetryTask,
  botTaskStatus,
  botTasks,
} from '../bots';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('bots api task commands', () => {
  it('lists all bot tasks or filters by bot id', async () => {
    await botTasks();
    expect(invokeMock).toHaveBeenCalledWith('bot_tasks', { botId: undefined });
    await botTasks('bot-1');
    expect(invokeMock).toHaveBeenLastCalledWith('bot_tasks', { botId: 'bot-1' });
  });

  it('cancels, retries and reads a single task by id', async () => {
    await botCancelTask('task-1');
    expect(invokeMock).toHaveBeenLastCalledWith('bot_cancel_task', { taskId: 'task-1' });
    await botRetryTask('task-2');
    expect(invokeMock).toHaveBeenLastCalledWith('bot_retry_task', { taskId: 'task-2' });
    await botTaskStatus('task-3');
    expect(invokeMock).toHaveBeenLastCalledWith('bot_task_status', { taskId: 'task-3' });
  });
});
