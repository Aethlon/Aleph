import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import ThreadRunLine, { threadRunOutcome } from '../ThreadRunLine';

describe('threadRunOutcome', () => {
  it('keeps a stopped run distinct from a failed one', () => {
    expect(threadRunOutcome('stopped')).toBe('stopped');
    expect(threadRunOutcome('cancelled')).toBe('stopped');
    expect(threadRunOutcome('aborted')).toBe('stopped');
    expect(threadRunOutcome('failed')).toBe('failed');
    expect(threadRunOutcome('error')).toBe('failed');
  });

  it('reads suspended, paused, timed-out and abandoned runs as interrupted', () => {
    for (const status of ['interrupted', 'suspended', 'paused', 'timeout', 'timed_out', 'abandoned']) {
      expect(threadRunOutcome(status), status).toBe('interrupted');
    }
  });

  it('reads the completed spellings and rejects unknown statuses', () => {
    expect(threadRunOutcome('completed')).toBe('completed');
    expect(threadRunOutcome('done')).toBe('completed');
    expect(threadRunOutcome('success')).toBe('completed');
    expect(threadRunOutcome('  FAILED  ')).toBe('failed');
    expect(threadRunOutcome('')).toBeNull();
    expect(threadRunOutcome(null)).toBeNull();
    expect(threadRunOutcome('mystery')).toBeNull();
  });
});

describe('ThreadRunLine', () => {
  it('labels a stopped run as stopped, never as failed', () => {
    render(<ThreadRunLine outcome="stopped" />);
    const row = screen.getByRole('note');
    expect(row).toHaveTextContent('Run stopped');
    expect(row).not.toHaveTextContent(/failed/i);
  });

  it('keeps a reason and the no-reply note visible', () => {
    render(<ThreadRunLine outcome="failed" reason="provider error" noReply />);
    expect(screen.getByRole('note')).toHaveTextContent('Run failed · provider error · No reply was saved.');
  });
});
