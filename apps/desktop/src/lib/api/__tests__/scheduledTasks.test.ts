import { describe, expect, it, vi } from 'vitest';
import {
  formatScheduleLabel,
  parseScheduleSlashCommand,
  scheduledTasksCreateAutomation,
  type ScheduledTask,
} from '../scheduledTasks';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

describe('scheduledTasks slash parsing and labels', () => {
  it('parses interval slash syntax with units', () => {
    expect(parseScheduleSlashCommand('/schedule every 15m run unit tests')).toEqual({
      kind: 'create',
      trigger: 'interval',
      interval_minutes: 15,
      prompt: 'run unit tests',
    });
    expect(parseScheduleSlashCommand('/schedule 2h audit dependencies')).toEqual({
      kind: 'create',
      trigger: 'interval',
      interval_minutes: 120,
      prompt: 'audit dependencies',
    });
  });

  it('parses daily and on-chat triggers', () => {
    expect(parseScheduleSlashCommand('/schedule daily 09:30 summarize git log')).toEqual({
      kind: 'create',
      trigger: 'daily',
      daily_time: '09:30',
      prompt: 'summarize git log',
    });
    expect(parseScheduleSlashCommand('/schedule on-chat "auth|oauth": check security headers')).toEqual({
      kind: 'create',
      trigger: 'on_chat',
      chat_pattern: 'auth|oauth',
      prompt: 'check security headers',
    });
    expect(parseScheduleSlashCommand('/schedule on-chat inspect performance')).toEqual({
      kind: 'create',
      trigger: 'on_chat',
      prompt: 'inspect performance',
    });
  });

  it('opens schedule list or delegates natural language', () => {
    expect(parseScheduleSlashCommand('/schedule')).toEqual({ kind: 'open_tasks' });
    expect(parseScheduleSlashCommand('/schedule list')).toEqual({ kind: 'open_tasks' });
    expect(parseScheduleSlashCommand('/schedule remind me next sprint')).toBeNull();
  });

  it('formats concise trigger labels', () => {
    const base: ScheduledTask = {
      id: 's1',
      dir: '/repo',
      name: 'Test',
      prompt: 'Run tests',
      trigger: 'on_chat',
      interval_minutes: 60,
      chat_pattern: null,
      enabled: true,
      worktree: false,
      created_at_ms: 0,
      updated_at_ms: 0,
      run_count: 0,
    };
    expect(formatScheduleLabel(base)).toBe('On every regular chat');
    expect(formatScheduleLabel({ ...base, chat_pattern: 'billing' })).toBe('On chat (billing)');
    expect(formatScheduleLabel({ ...base, trigger: 'daily', daily_time: '08:15' })).toBe('Daily at 08:15');
    expect(formatScheduleLabel({ ...base, trigger: 'interval', interval_minutes: 180 })).toBe('Every 3h');
    expect(formatScheduleLabel({ ...base, trigger: 'at' })).toBe('One-shot');
  });

  it('creates crew automations through scheduled_tasks_create_automation', async () => {
    invokeMock.mockResolvedValueOnce({ id: 'sched-1' });
    const input = {
      dir: '/repo',
      name: 'Crew sweep',
      prompt: 'Inspect the queue',
      trigger_kind: 'every',
      interval_minutes: 30,
      bot_id: 'bot-scout',
      timeout_ms: 60_000,
    };
    await scheduledTasksCreateAutomation(input);
    expect(invokeMock).toHaveBeenCalledWith('scheduled_tasks_create_automation', { input });
  });
});
