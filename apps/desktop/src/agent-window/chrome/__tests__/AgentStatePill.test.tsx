import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import AgentStatePill from '../AgentStatePill';

describe('AgentStatePill', () => {
  it('stays out of the way when the session is idle', () => {
    const { container } = render(
      <AgentStatePill
        running={false}
        starting={false}
        pendingPlan={false}
        thinking={false}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it('describes a running tool in plain language', () => {
    render(
      <AgentStatePill
        running
        starting={false}
        pendingPlan={false}
        thinking={false}
        tool="run_command"
      />,
    );
    expect(screen.getByRole('status')).toHaveTextContent('Agent is running a command');
  });

  it('falls back to a readable tool name for tools it does not know', () => {
    render(
      <AgentStatePill
        running
        starting={false}
        pendingPlan={false}
        thinking={false}
        tool="mcp__new_thing"
      />,
    );
    expect(screen.getByRole('status')).toHaveTextContent('Agent is using mcp new thing');
  });

  it('reports thinking before a tool call starts', () => {
    render(
      <AgentStatePill
        running
        starting={false}
        pendingPlan={false}
        thinking
      />,
    );
    expect(screen.getByRole('status')).toHaveTextContent('Agent is thinking');
  });

  it('marks a pending plan as waiting on the user', () => {
    render(
      <AgentStatePill
        running={false}
        starting={false}
        pendingPlan
        thinking={false}
      />,
    );
    const pill = screen.getByRole('status');
    expect(pill).toHaveTextContent('Agent is waiting for you');
    expect(pill.className).toContain('is-waiting');
  });

  it('surfaces a stalled run with its attempt count', () => {
    render(
      <AgentStatePill
        running
        starting={false}
        pendingPlan={false}
        thinking={false}
        stalled
        recovery={{ sessionId: 's1', kind: 'provider', attempt: 2, maxAttempts: 3 }}
      />,
    );
    const pill = screen.getByRole('status');
    expect(pill).toHaveTextContent('No update in a while');
    expect(pill).toHaveTextContent('Attempt 2 of 3');
    expect(pill.className).toContain('is-waiting');
  });

  it('describes a recovery step while the run is still alive', () => {
    render(
      <AgentStatePill
        running
        starting={false}
        pendingPlan={false}
        thinking={false}
        recovery={{ sessionId: 's1', kind: 'repair', attempt: 1, maxAttempts: 2 }}
      />,
    );
    expect(screen.getByRole('status')).toHaveTextContent('Fixing failed checks');
  });
});
