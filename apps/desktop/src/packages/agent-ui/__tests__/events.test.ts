import { describe, expect, it } from 'vitest';
import {
  isFailureStatus,
  isTerminalStatus,
  normalizeExecutionEvent,
  normalizeExecutionStatus,
} from '../tool-call/events';
import { approvalLabel, isApprovalBlocking, normalizeApprovalState } from '../approval/state';
import { reasoningFrom } from '../reasoning/trace';
import { RAW_EXECUTION_EVENTS } from '../fixtures/events';

describe('execution status normalization', () => {
  it('distinguishes every lifecycle state', () => {
    expect(normalizeExecutionStatus('queued')).toBe('pending');
    expect(normalizeExecutionStatus('streaming')).toBe('running');
    expect(normalizeExecutionStatus('done')).toBe('completed');
    expect(normalizeExecutionStatus('error')).toBe('failed');
    expect(normalizeExecutionStatus('rejected')).toBe('denied');
    expect(normalizeExecutionStatus('stopped')).toBe('cancelled');
  });

  it('never renders a stop or abort as a failure', () => {
    for (const raw of ['stopped', 'stop', 'aborted', 'cancelled', 'canceled', 'interrupted', 'killed']) {
      const status = normalizeExecutionStatus(raw);
      expect(status).toBe('cancelled');
      expect(isFailureStatus(status)).toBe(false);
      expect(isTerminalStatus(status)).toBe(true);
    }
  });

  it('keeps denied separate from failed', () => {
    expect(normalizeExecutionStatus('denied')).toBe('denied');
    expect(isFailureStatus(normalizeExecutionStatus('denied'))).toBe(false);
  });

  it('defaults unknown spellings to pending rather than inventing an outcome', () => {
    expect(normalizeExecutionStatus('mystery')).toBe('pending');
    expect(normalizeExecutionStatus(undefined)).toBe('pending');
  });

  it('tolerates malformed wire values instead of throwing', () => {
    expect(normalizeExecutionStatus(42)).toBe('pending');
    expect(normalizeExecutionStatus({ status: 'done' })).toBe('pending');
    expect(normalizeExecutionStatus('   ')).toBe('pending');
    expect(normalizeExecutionEvent(null)).toMatchObject({
      id: '',
      tool: '',
      status: 'pending',
      terminal: false,
      failed: false,
    });
    expect(
      normalizeExecutionEvent({ status: 42 as unknown as string }).status,
    ).toBe('pending');
  });

  it('normalizes a raw event without synthesizing fields', () => {
    const withoutReasoning = normalizeExecutionEvent({ id: 'e', tool: 'read_file', status: 'done' });
    expect(withoutReasoning).toMatchObject({ id: 'e', tool: 'read_file', status: 'completed', terminal: true, failed: false });
    expect('reasoning' in withoutReasoning).toBe(false);

    const withReasoning = normalizeExecutionEvent({
      id: 'e2',
      tool: 'read_file',
      status: 'done',
      reasoning: 'read before write',
    });
    expect(withReasoning.reasoning).toBe('read before write');
  });

  it('maps the fixture stream to the expected states', () => {
    expect(RAW_EXECUTION_EVENTS.map((event) => normalizeExecutionEvent(event).status)).toEqual([
      'pending',
      'running',
      'completed',
      'failed',
      'cancelled',
      'denied',
      'completed',
      'completed',
    ]);
  });
});

describe('approval state', () => {
  it('is blocking only while pending', () => {
    expect(normalizeApprovalState('requested')).toBe('pending');
    expect(isApprovalBlocking('pending')).toBe(true);
    for (const raw of ['approved', 'denied', 'expired']) {
      expect(isApprovalBlocking(normalizeApprovalState(raw))).toBe(false);
    }
  });

  it('labels every state', () => {
    expect(approvalLabel('pending')).toBe('Waiting on approval');
    expect(approvalLabel('approved')).toBe('Approved');
    expect(approvalLabel('denied')).toBe('Denied');
    expect(approvalLabel('expired')).toBe('Expired');
  });
});

describe('reasoning', () => {
  it('is rendered only when the model provided it', () => {
    expect(reasoningFrom({ reasoning: 'because' })?.text).toBe('because');
    expect(reasoningFrom({ reasoning: '' })).toBeNull();
    expect(reasoningFrom({ reasoning: '   ' })).toBeNull();
    expect(reasoningFrom({})).toBeNull();
    expect(reasoningFrom(undefined)).toBeNull();
  });
});
