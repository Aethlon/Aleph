import { describe, expect, it } from 'vitest';
import {
  buildAutomationWorkflow,
  buildNodeGenUiSpec,
  formatNextRunLabel,
  formatScheduleCadence,
} from '../automationGraph';
import type { ScheduledTask } from '../../../lib/api/scheduledTasks';

function sampleTask(overrides: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: 'sched-1',
    dir: '/tmp/haru',
    name: 'Nightly lint & test guard',
    prompt: 'Scan changed files; fix lint warnings; summarize report',
    trigger: 'interval',
    interval_minutes: 60,
    enabled: true,
    worktree: true,
    created_at_ms: 1_700_000_000_000,
    updated_at_ms: 1_700_000_000_000,
    run_count: 3,
    ...overrides,
  };
}

describe('automationGraph', () => {
  it('synthesizes dynamic nodes from prompt clauses and live session tool traces', () => {
    const task = sampleTask({ last_status: 'running', last_session_id: 'sess-123456' });
    const dynamic = buildAutomationWorkflow(task);
    expect(dynamic.nodes.length).toBeGreaterThanOrEqual(4);
    expect(dynamic.nodes[0]?.kind).toBe('trigger');
    expect(dynamic.edges.length).toBe(dynamic.nodes.length - 1);

    const live = buildAutomationWorkflow(task, {
      sessionId: 'sess-123456',
      status: 'running',
      tools: [
        { name: 'batch_read', status: 'ok' },
        { name: 'apply_patch', status: 'running' },
      ],
    });
    expect(live.nodes.some((n) => n.label === 'apply_patch' && n.status === 'running')).toBe(true);
    expect(live.edges.some((e) => e.active)).toBe(true);
  });

  it('respects agent-defined workflow_json nodes and builds GenUI node specs', () => {    const task = sampleTask({
      workflow_json: JSON.stringify({
        nodes: [
          {
            id: 'trig',
            label: 'PR Webhook',
            kind: 'trigger',
            genui: {
              title: 'PR Listener',
              blocks: [{ type: 'metrics', items: [{ label: 'Matches', value: '12' }] }],
            },
          },
          { id: 'worker', label: 'Code Reviewer', kind: 'agent' },
        ],
        edges: [{ from: 'trig', to: 'worker', label: 'on diff' }],
      }),
    });

    const wf = buildAutomationWorkflow(task);
    expect(wf.nodes).toHaveLength(2);
    expect(wf.edges[0]).toMatchObject({ from: 'trig', to: 'worker' });
    const spec = buildNodeGenUiSpec(task, wf.nodes[0], wf);
    expect(spec.title).toBe('PR Listener');
    expect(spec.blocks).toHaveLength(1);
  });

  it('words cadence from the stored trigger fields only', () => {
    expect(formatScheduleCadence(sampleTask({ trigger: 'daily', daily_time: '09:00' }))).toBe(
      'Every day · 09:00',
    );
    expect(formatScheduleCadence(sampleTask({ interval_minutes: 1 }))).toBe('Every minute');
    expect(formatScheduleCadence(sampleTask({ interval_minutes: 30 }))).toBe('Every 30 minutes');
    expect(formatScheduleCadence(sampleTask({ interval_minutes: 60 }))).toBe('Every hour');
    expect(formatScheduleCadence(sampleTask({ interval_minutes: 120 }))).toBe('Every 2 hours');
    expect(formatScheduleCadence(sampleTask({ interval_minutes: 1440 }))).toBe('Every day');
    expect(formatScheduleCadence(sampleTask({ trigger: 'manual' }))).toBe('Manual run');
    expect(formatScheduleCadence(sampleTask({ trigger: 'on_chat', chat_pattern: 'auth' }))).toBe(
      'On chat (auth)',
    );
  });

  it('shows the stored next run, or that a timed task runs on schedule', () => {
    const now = 1_700_000_100_000;
    expect(formatNextRunLabel(sampleTask({ next_run_at_ms: now + 90 * 60_000 }), now)).toBe(
      'Next run in 1h 30m',
    );
    expect(formatNextRunLabel(sampleTask(), now)).toBe('Runs on schedule');
    expect(formatNextRunLabel(sampleTask({ trigger: 'daily', daily_time: '09:00' }), now)).toBe(
      'Runs on schedule',
    );
    expect(formatNextRunLabel(sampleTask({ enabled: false, next_run_at_ms: now + 60_000 }), now)).toBeNull();
    expect(formatNextRunLabel(sampleTask({ trigger: 'manual' }), now)).toBeNull();
    expect(formatNextRunLabel(sampleTask({ trigger: 'on_chat' }), now)).toBeNull();
  });

  it('labels synthesized worker nodes with the selected specialist', () => {
    const task = sampleTask({ prompt: 'Review the working tree', agent: 'pr-review' });
    const wf = buildAutomationWorkflow(task);
    const worker = wf.nodes.find((n) => n.kind === 'agent');
    expect(worker?.label).toBe('PR Reviewer Worker');
    expect(worker?.role).toContain('PR Reviewer');
  });
});
