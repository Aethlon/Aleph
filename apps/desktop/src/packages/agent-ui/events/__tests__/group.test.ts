import { describe, expect, it } from 'vitest';
import { parseRuntimeEvent } from '../parse';
import {
  filterRuntimeGroups,
  groupRuntimeEvents,
  runtimeEventCount,
  runtimeFilterChips,
} from '../group';
import type { RuntimeEventView } from '../types';

function event(kind: string, seq: number, payload: Record<string, unknown> = {}): RuntimeEventView {
  const parsed = parseRuntimeEvent({ kind, seq, tsMs: 1000 + seq, payload });
  if (!parsed) throw new Error(`did not parse: ${kind}`);
  return parsed;
}

describe('runtime event grouping', () => {
  it('folds consecutive events of the same kind and splits on a change', () => {
    const events = [
      event('gateway.request.retried', 1),
      event('gateway.request.retried', 2),
      event('gateway.request.retried', 3),
      event('quality.gate.completed', 4, { passed: true, findings: 0 }),
      event('ark.run.completed', 5, { status: 'completed' }),
    ];
    const groups = groupRuntimeEvents(events);
    expect(groups).toHaveLength(3);
    expect(groups[0]).toMatchObject({ kind: 'gateway.request.retried', count: 3 });
    expect(groups[0].firstTs).toBe(1001);
    expect(groups[0].lastTs).toBe(1003);
    expect(groups[1].kind).toBe('quality.gate.completed');
    expect(groups[2].kind).toBe('ark.run.completed');
  });

  it('keeps the worst severity of a folded group', () => {
    const groups = groupRuntimeEvents([
      event('tool.call.started', 1, { name: 'x' }),
      event('tool.call.started', 2, { name: 'x' }),
    ]);
    expect(groups).toHaveLength(1);
    // started is info; neither event claims a failure.
    expect(groups[0].severity).toBe('info');
  });

  it('counts every chip, including zero, with All as the event total', () => {
    const groups = groupRuntimeEvents([
      event('ark.run.started', 1, { status: 'running' }),
      event('ark.run.started', 2, { status: 'running' }),
      event('quality.gate.completed', 3, { passed: true, findings: 0 }),
      event('memory.stored', 4),
      event('skill.activated', 5, { name: 'react' }),
      event('recovery.resumed', 6),
      event('tool.call.completed', 7, { name: 'read_file' }),
      event('ark.future.thing', 8),
    ]);
    const chips = runtimeFilterChips(groups);
    const byId = Object.fromEntries(chips.map((chip) => [chip.id, chip.count]));
    expect(byId).toEqual({
      all: 8,
      ark: 3,
      quality: 1,
      memory: 1,
      skills: 1,
      recovery: 1,
      tools: 1,
    });
    expect(chips.map((chip) => chip.id)).toEqual(['all', 'ark', 'quality', 'memory', 'skills', 'recovery', 'tools']);
  });

  it('filters by family and keeps delivery order', () => {
    const groups = groupRuntimeEvents([
      event('ark.run.started', 1, { status: 'running' }),
      event('quality.gate.started', 2, { level: 'strict' }),
      event('memory.stored', 3),
      event('quality.gate.completed', 4, { passed: true, findings: 0 }),
    ]);
    expect(filterRuntimeGroups(groups, 'quality').map((group) => group.kind)).toEqual([
      'quality.gate.started',
      'quality.gate.completed',
    ]);
    expect(filterRuntimeGroups(groups, 'all')).toHaveLength(4);
    expect(runtimeEventCount(groups)).toBe(4);
  });

  it('returns no groups for no events', () => {
    expect(groupRuntimeEvents([])).toEqual([]);
    expect(runtimeFilterChips([]).every((chip) => chip.count === 0)).toBe(true);
  });
});
