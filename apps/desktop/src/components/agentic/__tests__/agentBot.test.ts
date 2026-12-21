import { describe, expect, it } from 'vitest';
import { agentBotFor, agentBotRunState } from '../AgentBot';

describe('agentBotRunState', () => {
  it('does not paint a stopped run as failed', () => {
    for (const status of ['cancelled', 'canceled', 'stopped', 'aborted']) {
      expect(agentBotRunState(status), status).toBe('idle');
    }
  });

  it('keeps a real failure red and a completion successful', () => {
    expect(agentBotRunState('failed')).toBe('failed');
    expect(agentBotRunState('error')).toBe('failed');
    expect(agentBotRunState('completed')).toBe('success');
    expect(agentBotRunState('success')).toBe('success');
  });

  it('shows blocked states and treats unknown live states as working', () => {
    expect(agentBotRunState('retrying')).toBe('blocked');
    expect(agentBotRunState('paused')).toBe('blocked');
    expect(agentBotRunState('pending')).toBe('idle');
    expect(agentBotRunState('streaming')).toBe('working');
  });
});

describe('agentBotFor', () => {
  it('maps known roles and falls back to Vanta or Byte', () => {
    expect(agentBotFor('security').id).toBe('sentry');
    expect(agentBotFor('pr-review').id).toBe('pip');
    expect(agentBotFor(undefined).id).toBe('vanta');
    expect(agentBotFor('unmapped-role').id).toBe('byte');
  });
});
