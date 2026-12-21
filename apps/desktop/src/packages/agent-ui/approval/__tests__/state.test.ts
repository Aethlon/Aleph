import { describe, expect, it } from 'vitest';
import {
  approvalLabel,
  isApprovalBlocking,
  normalizeApprovalState,
  type ApprovalState,
} from '../state';

describe('normalizeApprovalState', () => {
  it('normalises every answer spelling', () => {
    expect(normalizeApprovalState('requested')).toBe('pending');
    expect(normalizeApprovalState(' WAITING ')).toBe('pending');
    expect(normalizeApprovalState('accepted')).toBe('approved');
    expect(normalizeApprovalState('granted')).toBe('approved');
    expect(normalizeApprovalState('rejected')).toBe('denied');
    expect(normalizeApprovalState('declined')).toBe('denied');
    expect(normalizeApprovalState('timeout')).toBe('expired');
  });

  it('reads a stopped run as expired, not as an answer', () => {
    for (const raw of ['cancelled', 'canceled', 'aborted', 'revoked']) {
      expect(normalizeApprovalState(raw), raw).toBe('expired');
    }
  });

  it('falls back to pending for an unknown state so a gate is never hidden', () => {
    expect(normalizeApprovalState('future-state')).toBe('pending');
    expect(normalizeApprovalState('')).toBe('pending');
    expect(normalizeApprovalState(null)).toBe('pending');
    expect(normalizeApprovalState(undefined)).toBe('pending');
  });
});

describe('approval helpers', () => {
  it('only pending blocks a tool call', () => {
    for (const state of ['pending', 'approved', 'denied', 'expired'] as ApprovalState[]) {
      expect(isApprovalBlocking(state), state).toBe(state === 'pending');
    }
  });

  it('labels every state', () => {
    expect(approvalLabel('pending')).toBe('Waiting on approval');
    expect(approvalLabel('approved')).toBe('Approved');
    expect(approvalLabel('denied')).toBe('Denied');
    expect(approvalLabel('expired')).toBe('Expired');
  });
});
