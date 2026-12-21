/** The rail is the second entry into split view: its per-session menu opens
 *  the chosen thread on the right and the rail selection follows that pane. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';

vi.mock('../../conversations/useConversations', () => ({
  refreshConversations: vi.fn().mockResolvedValue(undefined),
}));
vi.mock('../../../lib/api/harness', () => ({
  harnessThreadDelete: vi.fn(),
}));

import Rail from '../Rail';
import { useAgentWindowStore } from '../../agentStore';
import type { ConversationItem } from '../../conversations/useConversations';

function item(threadId: string, title: string, startedAtMs: number): ConversationItem {
  return {
    sessionId: `s-${threadId}`,
    threadId,
    sessionIds: [`s-${threadId}`],
    dir: '/p',
    title,
    status: 'completed',
    startedAtMs,
    running: false,
  };
}

const left = item('t2', 'Ship split view', 2);
const right = item('t1', 'Fix login', 1);

beforeEach(() => {
  useAgentWindowStore.setState({
    view: 'conversation',
    openConversationId: left.threadId,
    split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
    navStack: [{ view: 'conversation', conversationId: left.threadId }],
    navIndex: 0,
    sessions: [],
    pending: [],
    closedThreadIds: [],
  });
});

afterEach(() => {
  cleanup();
});

describe('rail split action', () => {
  it('opens the chosen session on the right and selects it', async () => {
    render(<Rail groups={[]} flat={[left, right]} loading={false} />);

    fireEvent.contextMenu(screen.getByRole('button', { name: /^Fix login/ }), {
      clientX: 24,
      clientY: 24,
    });
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Open in split' }));

    const state = useAgentWindowStore.getState();
    expect(state.split.active).toBe(true);
    expect(state.split.secondaryConversationId).toBe('t1');
    expect(state.split.focusedPane).toBe('secondary');
    // Selection follows the focused pane, not always the left thread.
    expect(screen.getByRole('button', { name: /^Fix login/ })).toHaveAttribute(
      'aria-current',
      'true',
    );
    expect(screen.getByRole('button', { name: /^Ship split view/ })).not.toHaveAttribute(
      'aria-current',
    );
  });

  it('closes the split from the same row menu', async () => {
    useAgentWindowStore.setState({
      split: { active: true, ratio: 0.5, secondaryConversationId: 't1', focusedPane: 'secondary' },
    });
    render(<Rail groups={[]} flat={[left, right]} loading={false} />);

    fireEvent.contextMenu(screen.getByRole('button', { name: /^Fix login/ }), {
      clientX: 24,
      clientY: 24,
    });
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Close split view' }));

    expect(useAgentWindowStore.getState().split.active).toBe(false);
  });

  it('a normal row click still replaces the left pane', () => {
    render(<Rail groups={[]} flat={[left, right]} loading={false} />);

    fireEvent.click(screen.getByRole('button', { name: /^Fix login/ }));

    expect(useAgentWindowStore.getState().openConversationId).toBe('t1');
    expect(useAgentWindowStore.getState().split.active).toBe(false);
  });
});
