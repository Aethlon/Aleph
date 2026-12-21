import { describe, expect, it } from 'vitest';
import {
  agentDraftFromForm,
  parseIntervalMs,
  triggerDraftFromForm,
} from '../config';
import { formatRelative, modelLabel, statusTone } from '../format';
import { triggerScheduleLabel, type CrewTrigger } from '../types';

describe('crew format helpers', () => {
  const now = 1_700_000_000_000;

  it('formats relative times in both directions and never invents one', () => {
    expect(formatRelative(now, now)).toBe('just now');
    expect(formatRelative(now - 5 * 60_000, now)).toBe('5m ago');
    expect(formatRelative(now - 3 * 3_600_000, now)).toBe('3h ago');
    expect(formatRelative(now + 2 * 60_000, now)).toBe('in 2m');
    expect(formatRelative(0, now)).toBe('never');
    expect(formatRelative(null, now)).toBe('never');
  });

  it('maps statuses to tones with a neutral fallback', () => {
    expect(statusTone('running')).toBe('running');
    expect(statusTone('queued')).toBe('warning');
    expect(statusTone('failed')).toBe('failed');
    expect(statusTone('active')).toBe('live');
    expect(statusTone('disabled')).toBe('idle');
    expect(statusTone('who-knows')).toBe('neutral');
  });

  it('labels a model from provider and model parts', () => {
    expect(modelLabel('anthropic', 'claude-sonnet-4-5')).toBe('anthropic · claude-sonnet-4-5');
    expect(modelLabel('  ', '')).toBe('no model set');
    expect(modelLabel('openai', '')).toBe('openai');
  });

  it('renders a trigger schedule from either schedule shape', () => {
    const base: CrewTrigger = {
      id: 't', name: '', agent_id: 'a', kind: 'schedule', prompt_template: '',
      enabled: true, concurrency: 'skip', dir: '', task_kind: '', apply: false,
      fire_count: 0, skipped_count: 0, created_at_ms: 0, updated_at_ms: 0,
    };
    expect(triggerScheduleLabel({ ...base, schedule: { type: 'interval', every_ms: 900_000 } })).toBe('every 15m');
    expect(triggerScheduleLabel({ ...base, schedule: { type: 'cron', expr: '0 9 * * 1-5' } })).toBe('cron 0 9 * * 1-5');
    expect(triggerScheduleLabel({ ...base, schedule: null })).toBe('');
  });
});

describe('crew form mapping', () => {
  it('trims the agent draft and drops empty fields', () => {
    expect(
      agentDraftFromForm({ name: '  Inbox  ', model: ' gpt-5 ', description: '   ' }),
    ).toEqual({ name: 'Inbox', model: 'gpt-5', description: undefined, provider: undefined, system_prompt: undefined, cwd: undefined });
  });

  it('parses interval shorthand', () => {
    expect(parseIntervalMs('15m')).toBe(900_000);
    expect(parseIntervalMs('90s')).toBe(90_000);
    expect(parseIntervalMs('2h')).toBe(7_200_000);
    expect(parseIntervalMs('250ms')).toBe(250);
    expect(parseIntervalMs('soon')).toBe(0);
  });

  it('builds a cron trigger draft by default and an interval one on request', () => {
    const cron = triggerDraftFromForm('agent-1', {
      kind: 'schedule',
      name: 'Nightly',
      prompt_template: 'audit',
      schedule_mode: 'cron',
      schedule_value: '0 2 * * *',
    });
    expect(cron.agent_id).toBe('agent-1');
    expect(cron.schedule).toEqual({ type: 'cron', expr: '0 2 * * *' });

    const interval = triggerDraftFromForm('agent-1', {
      kind: 'schedule',
      schedule_mode: 'interval',
      schedule_value: '30m',
    });
    expect(interval.schedule).toEqual({ type: 'interval', every_ms: 1_800_000 });

    const manual = triggerDraftFromForm('agent-1', { kind: 'manual' });
    expect(manual.schedule).toBeUndefined();
    expect(manual.enabled).toBe(true);
  });
});
