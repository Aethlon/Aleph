/**
 * Rail session actions are deliberately separate:
 * - the visible row control closes/hides the thread (it never deletes or stops
 *   the run);
 * - permanent deletion lives in the shared context menu and the existing
 *   confirmation dialog.
 *
 * These tests also pin the keyboard context-menu path (Shift+F10/ContextMenu)
 * and focus handoff after close, reopen and cancel.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { refreshMock, deleteMock } = vi.hoisted(() => ({
  refreshMock: vi.fn().mockResolvedValue(undefined),
  deleteMock: vi.fn().mockResolvedValue({
    deleted_runs: 1,
    deleted_events: 1,
    deleted_turn_items: 1,
    removed_sessions: ['s1'],
  }),
}));

vi.mock('../../conversations/useConversations', () => ({
  refreshConversations: refreshMock,
}));
vi.mock('../../../lib/api/harness', () => ({
  harnessThreadDelete: deleteMock,
}));

import Rail from '../Rail';
import { useAgentWindowStore } from '../../agentStore';
import type { ConversationItem } from '../../conversations/useConversations';

const item: ConversationItem = {
  sessionId: 's1',
  threadId: 't1',
  sessionIds: ['s1'],
  dir: '/p',
  title: 'Fix login',
  status: 'completed',
  startedAtMs: Date.now(),
  running: false,
};

beforeEach(() => {
  useAgentWindowStore.setState({
    view: 'home',
    pending: [],
    sessions: [],
    openConversationId: null,
    closedThreadIds: [],
    syncNote: null,
  });
  refreshMock.mockClear();
  deleteMock.mockClear();
});

afterEach(() => {
  cleanup();
});

describe('rail session close vs delete', () => {
  it('the visible action closes/hides without invoking delete', async () => {
    render(<Rail groups={[]} flat={[item]} loading={false} />);

    expect(screen.queryByRole('button', { name: /Delete Fix login/ })).not.toBeInTheDocument();
    const closeButton = screen.getByRole('button', { name: 'Close Fix login' });
    expect(closeButton.parentElement?.tagName).not.toBe('BUTTON');

    fireEvent.click(closeButton);

    await waitFor(() => {
      expect(screen.queryByRole('button', { name: /^Fix login/ })).not.toBeInTheDocument();
    });
    expect(deleteMock).not.toHaveBeenCalled();
    expect(useAgentWindowStore.getState().closedThreadIds).toContain('t1');
    expect(screen.getByText('No open sessions')).toBeInTheDocument();
    await waitFor(() => {
      expect(document.activeElement).toBe(screen.getByLabelText('Search sessions'));
    });
  });

  it('reopening from history clears the hidden state and restores the row', async () => {
    useAgentWindowStore.setState({ closedThreadIds: ['t1'] });
    render(<Rail groups={[]} flat={[item]} loading={false} />);
    expect(screen.queryByRole('button', { name: /^Fix login/ })).not.toBeInTheDocument();

    useAgentWindowStore.getState().openConversation('t1');

    expect(await screen.findByRole('button', { name: /^Fix login/ })).toBeInTheDocument();
    expect(useAgentWindowStore.getState().closedThreadIds).toEqual([]);
  });

  it('keyboard context menu exposes delete only after confirmation, and cancel restores focus', async () => {
    render(<Rail groups={[]} flat={[item]} loading={false} />);
    const row = screen.getByRole('button', { name: /^Fix login/ });
    row.focus();

    fireEvent.keyDown(row, { key: 'F10', shiftKey: true });
    const menu = await screen.findByRole('menu', { name: 'Session actions' });
    expect(menu).toBeInTheDocument();
    expect(screen.getByRole('menuitem', { name: 'Close session' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('menuitem', { name: 'Delete session permanently' }));
    expect(await screen.findByRole('dialog', { name: 'Delete this session?' })).toBeInTheDocument();
    expect(deleteMock).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => {
      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    });
    expect(deleteMock).not.toHaveBeenCalled();
    await waitFor(() => {
      expect(document.activeElement).toBe(row);
    });
  });

  it('confirmation invokes permanent delete only after the explicit action', async () => {
    render(<Rail groups={[]} flat={[item]} loading={false} />);
    const row = screen.getByRole('button', { name: /^Fix login/ });

    fireEvent.contextMenu(row, { clientX: 24, clientY: 24 });
    expect(await screen.findByRole('menu', { name: 'Session actions' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('menuitem', { name: 'Delete session permanently' }));
    await screen.findByRole('dialog', { name: 'Delete this session?' });

    fireEvent.click(screen.getByRole('button', { name: 'Delete session' }));
    await waitFor(() => {
      expect(deleteMock).toHaveBeenCalledWith('t1', '/p');
    });
  });

  it('closing a live session never cancels it, and its delete menu item stays guarded', async () => {
    const running = { ...item, status: 'running', running: true };
    render(<Rail groups={[]} flat={[running]} loading={false} />);

    const closeButton = screen.getByRole('button', { name: 'Close Fix login' });
    expect(closeButton).toBeEnabled();
    fireEvent.click(closeButton);
    expect(deleteMock).not.toHaveBeenCalled();
    expect(useAgentWindowStore.getState().syncNote).toContain('run continues');

    useAgentWindowStore.getState().openConversation('t1');
    const row = await screen.findByRole('button', { name: /^Fix login/ });
    expect(row).toHaveAttribute('aria-current', 'true');
    expect(row.querySelector('.haru-lattice')).toBeInTheDocument();
    fireEvent.contextMenu(row, { clientX: 24, clientY: 24 });
    await screen.findByRole('menu', { name: 'Session actions' });
    expect(screen.getByRole('menuitem', { name: /Delete session permanently/ })).toBeDisabled();
  });
});
