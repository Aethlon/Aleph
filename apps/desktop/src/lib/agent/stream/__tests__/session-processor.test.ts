import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { globalEventBus } from '../event-bus';
import { SessionProcessor } from '../session-processor';
import type { ToolPart } from '../types';

function emit(topic: string, payload: unknown): void {
  globalEventBus.emit(topic, payload);
}

/** Shape the harness bridge produces for a `session.*` event. */
function sessionEvent(payload: Record<string, unknown>): Record<string, unknown> {
  return { name: 'session.tool.blocked', payload, ...payload };
}

let processor: SessionProcessor;

beforeEach(() => {
  globalEventBus.clear();
  processor = new SessionProcessor();
  processor.start();
});

afterEach(() => {
  processor.stop();
  globalEventBus.clear();
});

const toolParts = () =>
  processor
    .getState()
    .parts.filter((p): p is ToolPart => p.type === 'tool_call');

describe('tool call lifecycle', () => {
  it('accumulates a running call and completes it', () => {
    emit('agent-stream:tool_call_start', { type: 'tool_call_start', id: 't1', name: 'read_file', arguments: { path: 'a.ts' } });
    expect(toolParts()[0]).toMatchObject({ id: 't1', status: 'running' });
    expect(toolParts()[0].output).toBeUndefined();

    emit('agent-stream:tool_call_end', { type: 'tool_call_end', id: 't1', name: 'read_file', output: 'contents' });
    expect(toolParts()[0]).toMatchObject({ status: 'completed', output: 'contents' });
  });

  it('marks an error-prefixed result as failed', () => {
    emit('agent-stream:tool_call_start', { type: 'tool_call_start', id: 't1', name: 'read_file', arguments: {} });
    emit('agent-stream:tool_call_end', { type: 'tool_call_end', id: 't1', name: 'read_file', output: 'Error: no such file' });
    expect(toolParts()[0]).toMatchObject({ status: 'error' });
  });
});

describe('session.tool.blocked', () => {
  const reason = 'repeated call with identical arguments';

  it('attaches the refusal to the in-flight call with that name', () => {
    emit('agent-stream:tool_call_start', { type: 'tool_call_start', id: 't1', name: 'read_file', arguments: { path: 'a.ts' } });
    emit('session.tool.blocked', sessionEvent({ name: 'read_file', reason }));

    const parts = toolParts();
    expect(parts).toHaveLength(1);
    // A refusal neither ran nor failed, so the part stays `pending` and carries
    // the reason in `error` — the encoding `chat/tool-summary.ts` decodes into
    // the `blocked` display state.
    expect(parts[0]).toMatchObject({ id: 't1', name: 'read_file', status: 'pending', error: reason });
  });

  it('records the refusal in blockedTools', () => {
    emit('agent-stream:tool_call_start', { type: 'tool_call_start', id: 't1', name: 'read_file', arguments: {} });
    emit('session.tool.blocked', sessionEvent({ name: 'read_file', reason }));
    expect(processor.getState().blockedTools.get('t1')).toBe(reason);
  });

  it('records a part when no call was in flight, so the refusal is still visible', () => {
    emit('session.tool.blocked', sessionEvent({ name: 'grep', reason }));

    const parts = toolParts();
    expect(parts).toHaveLength(1);
    expect(parts[0]).toMatchObject({ name: 'grep', status: 'pending', error: reason, arguments: {} });
    expect(processor.getState().blockedTools.has(parts[0].id)).toBe(true);
  });

  it('targets the most recent matching call, not an older one', () => {
    emit('agent-stream:tool_call_start', { type: 'tool_call_start', id: 'first', name: 'read_file', arguments: {} });
    emit('agent-stream:tool_call_end', { type: 'tool_call_end', id: 'first', name: 'read_file', output: 'ok' });
    emit('agent-stream:tool_call_start', { type: 'tool_call_start', id: 'second', name: 'read_file', arguments: {} });
    emit('session.tool.blocked', sessionEvent({ name: 'read_file', reason }));

    const parts = toolParts();
    expect(parts[0]).toMatchObject({ id: 'first', status: 'completed' });
    expect(parts[1]).toMatchObject({ id: 'second', status: 'pending', error: reason });
  });

  it('leaves calls with a different name alone', () => {
    emit('agent-stream:tool_call_start', { type: 'tool_call_start', id: 't1', name: 'grep', arguments: {} });
    emit('session.tool.blocked', sessionEvent({ name: 'read_file', reason }));

    const parts = toolParts();
    expect(parts).toHaveLength(2);
    expect(parts[0]).toMatchObject({ id: 't1', status: 'running' });
    expect(parts[1]).toMatchObject({ name: 'read_file', status: 'pending' });
  });

  it('ignores a payload that is not a refusal', () => {
    emit('session.tool.blocked', { payload: { something: 'else' } });
    expect(toolParts()).toHaveLength(0);
    expect(processor.getState().blockedTools.size).toBe(0);
  });

  it('ignores a null or non-object payload', () => {
    emit('session.tool.blocked', null);
    emit('session.tool.blocked', 'nope');
    expect(toolParts()).toHaveLength(0);
  });

  it('accepts a bare payload as well as a bridged one', () => {
    emit('session.tool.blocked', { name: 'grep', reason });
    expect(toolParts()[0]).toMatchObject({ name: 'grep', status: 'pending', error: reason });
  });

  it('clears blockedTools on reset', () => {
    emit('session.tool.blocked', sessionEvent({ name: 'grep', reason }));
    expect(processor.getState().blockedTools.size).toBe(1);
    processor.reset();
    expect(processor.getState().blockedTools.size).toBe(0);
  });

  it('stops listening after stop()', () => {
    processor.stop();
    emit('session.tool.blocked', sessionEvent({ name: 'grep', reason }));
    expect(toolParts()).toHaveLength(0);
  });
});
