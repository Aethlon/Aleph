import { describe, expect, it } from 'vitest';
import {
  isRuntimeKind,
  jsonSafe,
  normalizeRuntimeKind,
  parseRuntimeEnvelope,
  parseRuntimeEvent,
  runtimeFamilyOf,
  runtimeNamespaceOf,
} from '../parse';

function parse(kind: string, payload: unknown, extra: Record<string, unknown> = {}) {
  return parseRuntimeEvent({ kind, payload, ...extra });
}

describe('runtime event parser', () => {
  it('parses every registered namespace family', () => {
    const cases: { kind: string; payload?: unknown; family: string; label: string }[] = [
      { kind: 'ark.run.started', payload: { status: 'running' }, family: 'ark', label: 'Run' },
      { kind: 'core.runtime.started', family: 'ark', label: 'Runtime' },
      { kind: 'core.session.opened', payload: { session: 's1' }, family: 'ark', label: 'Session' },
      { kind: 'skill.activated', payload: { name: 'react' }, family: 'skills', label: 'Skill' },
      { kind: 'codemode.script.completed', payload: { script: 's' }, family: 'tools', label: 'Code Mode' },
      { kind: 'tool.call.completed', payload: { name: 'read_file' }, family: 'tools', label: 'Tool' },
      { kind: 'agent.spawned', payload: { agent_id: 'a1' }, family: 'ark', label: 'Agent' },
      { kind: 'mailbox.enqueued', payload: { mailbox: 'm1', depth: 2 }, family: 'ark', label: 'Mailbox' },
      { kind: 'context.compacted', payload: { before_tokens: 10, after_tokens: 4 }, family: 'ark', label: 'Context' },
      { kind: 'vanta.context.retrieved', payload: { outcome: 'done' }, family: 'memory', label: 'Vanta' },
      { kind: 'memory.stored', payload: { scope: 'project' }, family: 'memory', label: 'Memory' },
      { kind: 'quality.gate.started', payload: { scope: { type: 'changed_files' }, level: 'strict' }, family: 'quality', label: 'Quality gate' },
      { kind: 'checkpoint.created', payload: { label: 'before edit' }, family: 'ark', label: 'Checkpoint' },
      { kind: 'gateway.request.retried', payload: { attempt: 2, max_attempts: 5 }, family: 'ark', label: 'Gateway' },
      { kind: 'recovery.detected', payload: { kind: 'provider', attempt: 1 }, family: 'recovery', label: 'Recovery' },
    ];
    for (const testCase of cases) {
      const event = parse(testCase.kind, testCase.payload);
      expect(event, testCase.kind).not.toBeNull();
      expect(event?.kind, testCase.kind).toBe(testCase.kind);
      expect(event?.namespace, testCase.kind).toBe(runtimeNamespaceOf(testCase.kind));
      expect(event?.family, testCase.kind).toBe(testCase.family);
      expect(event?.label, testCase.kind).toBe(testCase.label);
      expect(event?.summary.length, testCase.kind).toBeGreaterThan(0);
    }
  });

  it('parses the typed ARK envelope with its scope, seq and timestamp', () => {
    const event = parseRuntimeEnvelope({
      event_id: 'evt-1',
      seq: 7,
      ts_ms: 1_700_000_000_000,
      scope: { project: 'C:/proj', thread: 't1', run: 'r1', agent: 'primary' },
      kind: 'ark.run.started',
      payload: { run: 'r1', status: 'running' },
    });
    expect(event).not.toBeNull();
    expect(event?.source).toBe('ark-envelope');
    expect(event?.id).toBe('evt-1');
    expect(event?.seq).toBe(7);
    expect(event?.ts).toBe(1_700_000_000_000);
    expect(event?.scope).toMatchObject({ project: 'C:/proj', thread: 't1', run: 'r1', agent: 'primary' });
    expect(event?.dedupeKeys).toEqual(['id:evt-1', 'seq:7']);
    expect(event?.summary).toContain('Run running');
  });

  it('parses the daemon BusEvent shape', () => {
    const event = parseRuntimeEnvelope({
      event: 'quality.check.completed',
      payload: { passed: true, findings: 0, duration_ms: 12 },
      seq: 9,
      ts_ms: 1000,
    });
    expect(event?.kind).toBe('quality.gate.completed');
    expect(event?.rawKind).toBe('quality.check.completed');
    expect(event?.quality).toMatchObject({ passed: true, findings: 0, durationMs: 12 });
  });

  it('reads the real Tauri wrapper fields (__haru_seq / __haru_ts, nested payload)', () => {
    const event = parseRuntimeEvent({
      kind: 'session.run.recovery',
      payload: {
        name: 'session.run.recovery',
        payload: { kind: 'provider', attempt: 2, max_attempts: 5, wait_seconds: 1 },
        session_id: 's1',
        timestamp: 1234,
        __haru_seq: 42,
        __haru_ts: 9999,
      },
    });
    expect(event?.seq).toBe(42);
    expect(event?.ts).toBe(9999);
    expect(event?.scope.session).toBe('s1');
    expect(event?.kind).toBe('recovery.detected');
    expect(event?.recovery).toMatchObject({ phase: 'detected', kind: 'provider', attempt: 2, maxAttempts: 5 });
    expect(event?.summary).toContain('retrying the model request');
  });

  it('normalises existing quality events into the ARK registry', () => {
    expect(normalizeRuntimeKind('quality.check.started')).toBe('quality.gate.started');
    expect(normalizeRuntimeKind('quality.check.completed')).toBe('quality.gate.completed');
    expect(normalizeRuntimeKind('quality.violation')).toBe('quality.finding.reported');
    expect(normalizeRuntimeKind('session.memory.updated')).toBe('memory.stored');
    expect(normalizeRuntimeKind('agent-stream:memory_updated')).toBe('memory.stored');
    expect(normalizeRuntimeKind('ark.run.started')).toBe('ark.run.started');
  });

  it('builds a Quality Gate summary from the emitted completed payload', () => {
    const event = parse('quality.check.completed', {
      type: 'quality_check_completed',
      project_dir: 'C:/proj',
      level: 'strict',
      passed: false,
      findings: 5,
      new_findings: 3,
      baselined: 2,
      strict: 2,
      advisory: 3,
      affected_tests: 4,
      duration_ms: 321,
      truncated: true,
    });
    expect(event?.kind).toBe('quality.gate.completed');
    expect(event?.status).toBe('failed');
    expect(event?.severity).toBe('error');
    expect(event?.quality).toEqual({
      gate: 'strict',
      passed: false,
      findings: 5,
      newFindings: 3,
      baselined: 2,
      strict: 2,
      advisory: 3,
      affectedTests: 4,
      durationMs: 321,
      truncated: true,
      level: 'strict',
    });
    expect(event?.summary).toContain('Quality gate failed');
    expect(event?.summary).toContain('5 findings');
    expect(event?.summary).toContain('321 ms');
  });

  it('builds a Quality Gate summary from the typed ARK payload', () => {
    const event = parse('quality.gate.completed', {
      run: 'r1',
      gate: 'ark-boundaries',
      passed: false,
      findings: [
        { rule: 'forbidden-dependency', severity: 'error', file: 'a.rs', line: 2, message: 'no' },
        { rule: 'complexity', severity: 'warning', message: 'meh' },
      ],
    });
    expect(event?.quality).toMatchObject({
      gate: 'ark-boundaries',
      passed: false,
      findings: 2,
      strict: 1,
      advisory: 1,
    });
  });

  it('projects an instruction revision delta into changed sources and hashes', () => {
    const event = parse('session.instructions.updated', {
      thread_id: 't1',
      delta: {
        'AGENTS.md': 'abcdef0123456789',
        'old-rule.md': 'removed',
      },
    });
    expect(event?.kind).toBe('context.compiled');
    expect(event?.instruction?.changed).toEqual([{ source: 'AGENTS.md', hash: 'abcdef0123456789' }]);
    expect(event?.instruction?.removed).toEqual(['old-rule.md']);
    expect(event?.summary).toContain('Instructions updated');
    expect(event?.summary).toContain('abcdef0123');
  });

  it('bounds an instruction delta with hundreds of removed sources', () => {
    const delta = Object.fromEntries(
      Array.from({ length: 100 }, (_, index) => [`source-${index}.md`, 'removed']),
    );
    const event = parse('session.instructions.updated', { delta });
    expect(event?.instruction?.removed).toHaveLength(24);
    expect(event?.instruction?.changed).toHaveLength(0);
  });

  it('reads revision and total hash from a context snapshot', () => {
    const event = parse('session.context.snapshot', {
      session_id: 's1',
      used_tokens: 100,
      budget_tokens: 200,
      instructions: { revision: 12, total_hash: 'deadbeefcafebabe', layers: { 'L1.base': 'h1' } },
    });
    expect(event?.kind).toBe('context.snapshot');
    expect(event?.instruction).toMatchObject({ revision: '12', totalHash: 'deadbeefcafebabe' });
    expect(event?.summary).toContain('rev 12');
    expect(event?.summary).toContain('deadbeefca');
  });

  it('shows interrupted and resumed recovery rows', () => {
    const interrupted = parse('recovery.detected', { kind: 'context', attempt: 1, max_attempts: 2 });
    expect(interrupted?.summary).toContain('Interrupted');
    expect(interrupted?.summary).toContain('reducing context');
    expect(interrupted?.status).toBe('detected');

    const resumed = parse('recovery.resumed', { run: 'r1' });
    expect(resumed?.summary).toBe('Resumed after interruption');
    expect(resumed?.severity).toBe('success');

    const reconciled = parse('recovery.operation.reconciled', { operation: 'op1', outcome: 'reconciled' });
    expect(reconciled?.summary).toContain('Operation reconciled');
    expect(reconciled?.recovery?.operation).toBe('op1');
  });

  it('keeps unknown runtime kinds as a bounded generic row', () => {
    const event = parse('ark.future.thing', { anything: { deeply: { nested: { value: 1 } } } });
    expect(event).not.toBeNull();
    expect(event?.kind).toBe('ark.future.thing');
    expect(event?.family).toBe('ark');
    expect(event?.label).toBe('Runtime event');
    expect(event?.status).toBe('unknown');
    expect(event?.severity).toBe('info');
  });

  it('rejects non-runtime and empty kinds', () => {
    expect(parse('session.text.delta', { text: 'hi' })).toBeNull();
    expect(parse('agent-stream:text_delta', { text: 'hi' })).toBeNull();
    expect(parse('', {})).toBeNull();
    expect(parseRuntimeEnvelope(null)).toBeNull();
    expect(parseRuntimeEnvelope('quality.check.completed')).toBeNull();
  });

  it('never throws on malformed payloads', () => {
    const evil: Record<string, unknown> = {};
    Object.defineProperty(evil, 'boom', {
      enumerable: true,
      get() {
        throw new Error('getter exploded');
      },
    });
    evil['big'] = 10n as unknown;
    const cyclic: Record<string, unknown> = { ok: true };
    cyclic['self'] = cyclic;

    for (const payload of [evil, cyclic, undefined, null, 'not-an-object', 42, [1, 2, 3]]) {
      expect(() => parse('mailbox.enqueued', payload)).not.toThrow();
    }
    const event = parse('mailbox.enqueued', cyclic);
    expect(event?.payload).toMatchObject({ ok: true, self: '[circular]' });
    const big = parse('mailbox.enqueued', evil);
    expect(big?.payload).toMatchObject({ boom: '[unreadable]', big: '10' });
  });

  it('renders a shared reference twice instead of calling it circular', () => {
    const shared = { id: 1 };
    const safe = jsonSafe({ first: shared, second: shared });
    expect(safe).toEqual({ first: { id: 1 }, second: { id: 1 } });
    // Only a real cycle on the current path is marked.
    const cyclic: Record<string, unknown> = { ok: true };
    cyclic.self = cyclic;
    expect(jsonSafe(cyclic)).toMatchObject({ ok: true, self: '[circular]' });
  });

  it('keeps parsing when one payload field throws and the rest is valid', () => {
    const payload: Record<string, unknown> = { mailbox: 'm1', depth: 2 };
    Object.defineProperty(payload, 'broken', {
      enumerable: true,
      get() {
        throw new Error('getter exploded');
      },
    });
    const event = parse('mailbox.enqueued', payload);
    expect(event).not.toBeNull();
    expect(event?.summary).toContain('m1');
    expect((event?.payload as Record<string, unknown>).broken).toBe('[unreadable]');
  });

  it('bounds jsonSafe string, array and depth growth', () => {
    const long = 'x'.repeat(10_000);
    const wide = Array.from({ length: 500 }, (_, index) => index);
    const safe = jsonSafe({ long, wide, deep: { a: { b: { c: { d: { e: 1 } } } } } }) as Record<string, unknown>;
    expect(String(safe.long)).toHaveLength(2_000);
    expect(safe.wide).toHaveLength(50);
    expect(JSON.stringify(safe.deep)).toContain('[…]');
  });

  it('classifies namespaces', () => {
    expect(isRuntimeKind('ark.run.started')).toBe(true);
    expect(isRuntimeKind('quality.gate.completed')).toBe(true);
    expect(isRuntimeKind('session.text.delta')).toBe(false);
    expect(runtimeFamilyOf('tool')).toBe('tools');
    expect(runtimeFamilyOf('codemode')).toBe('tools');
    expect(runtimeFamilyOf('vanta')).toBe('memory');
    expect(runtimeFamilyOf('mystery')).toBe('other');
  });
});
