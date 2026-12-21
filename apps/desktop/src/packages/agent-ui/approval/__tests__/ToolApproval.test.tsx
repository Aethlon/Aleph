import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ToolApprovalRequest } from '../../../../store/agentRunStore';

const state = vi.hoisted(() => ({
  respondApproval: vi.fn(),
  approvals: [] as unknown[],
}));

vi.mock('../../../../store/agentRunStore', () => ({
  useAgentRunStore: (selector: (snapshot: typeof state) => unknown) => selector(state),
}));

import { ApprovalRow, ToolApprovalQueue } from '../ToolApproval';

function request(over: Partial<ToolApprovalRequest> = {}): ToolApprovalRequest {
  return {
    approvalId: 'a1',
    tool: 'run_command',
    resource: 'echo hi',
    risk: 'high',
    reason: 'writes outside the checkout',
    sentence: 'Haru wants to run a command',
    arguments: { command: 'echo hi' },
    receivedAt: 0,
    ...over,
  };
}

describe('ApprovalRow', () => {
  beforeEach(() => {
    state.respondApproval.mockReset();
    state.approvals = [];
  });

  it('re-enables the decisions when the invoke rejects', async () => {
    state.respondApproval.mockRejectedValueOnce(new Error('backend offline')).mockResolvedValueOnce(undefined);
    const user = userEvent.setup();
    render(<ApprovalRow request={request()} />);

    const approve = screen.getByRole('button', { name: 'Approve' });
    await user.click(approve);

    expect(await screen.findByRole('alert')).toHaveTextContent('backend offline');
    expect(approve).toBeEnabled();
    expect(screen.getByRole('button', { name: 'Deny' })).toBeEnabled();

    await user.click(approve);
    expect(state.respondApproval).toHaveBeenCalledTimes(2);
  });

  it('keeps a huge diff preview bounded', () => {
    const preview = Array.from({ length: 1_000 }, (_, index) => `+line ${index}`).join('\n');
    const { container } = render(<ApprovalRow request={request({ preview })} />);
    const diff = container.querySelector('.haru-approval-diff');
    // 400 rendered lines plus the truncation row.
    expect(diff?.querySelectorAll('[data-kind]')).toHaveLength(401);
    expect(diff).toHaveTextContent('600 more lines not shown');
  });

  it('tolerates a malformed arguments payload', () => {
    render(
      <ApprovalRow
        request={request({ arguments: null as unknown as Record<string, unknown> })}
      />,
    );
    expect(screen.getByTestId('tool-approval-row')).toBeInTheDocument();
  });
});

describe('ToolApprovalQueue', () => {
  beforeEach(() => {
    state.respondApproval.mockReset();
    state.approvals = Array.from({ length: 5 }, (_, index) =>
      request({ approvalId: `a${index}`, sentence: `Approval ${index}` }),
    );
  });

  it('renders at most max rows and reports the real total', () => {
    render(<ToolApprovalQueue max={3} />);
    expect(screen.getByText('5 actions need approval')).toBeInTheDocument();
    expect(screen.getAllByTestId('tool-approval-row')).toHaveLength(3);
  });

  it('scopes the queue to the given sessions', () => {
    state.approvals = [
      request({ approvalId: 'a1', sessionId: 's1' }),
      request({ approvalId: 'a2', sessionId: 's2' }),
    ];
    render(<ToolApprovalQueue sessionIds={new Set(['s1'])} />);
    expect(screen.getAllByTestId('tool-approval-row')).toHaveLength(1);
  });
});
