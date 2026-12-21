/**
 * The rail's Crew section is a compact notification strip: avatars only, with
 * unread badges, opening the Bots tab on click. With no notifications it shows
 * a quiet empty line.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { botListMock, crewSummaryMock, openBotThreadMock, openMainWindowMock } = vi.hoisted(() => ({
  botListMock: vi.fn(),
  crewSummaryMock: vi.fn(),
  openBotThreadMock: vi.fn().mockResolvedValue(true),
  openMainWindowMock: vi.fn().mockResolvedValue(true),
}));

vi.mock('../../conversations/useConversations', () => ({
  refreshConversations: vi.fn().mockResolvedValue(undefined),
}));
vi.mock('../../../lib/api/harness', () => ({
  harnessThreadDelete: vi.fn(),
}));
vi.mock('../../../lib/api/crewNotifications', () => ({
  crewNotificationSummary: crewSummaryMock,
}));
vi.mock('../../../lib/api/bots', () => ({
  botList: botListMock,
  botCreate: vi.fn(),
  botUpdate: vi.fn(),
  botDelete: vi.fn(),
  botRun: vi.fn(),
  botTasks: vi.fn().mockResolvedValue([]),
  botCancelTask: vi.fn().mockResolvedValue(true),
  botRetryTask: vi.fn().mockResolvedValue({ bot_id: 'b1', session_id: 's', thread_id: 't' }),
}));
vi.mock('../../../lib/windowAgent', () => ({
  openBotThreadInAgent: openBotThreadMock,
  openMainWindow: openMainWindowMock,
}));

import Rail from '../Rail';
import { useAgentWindowStore } from '../../agentStore';
import { useStore } from '../../../store';
import type { BotProfile } from '../../../lib/api/bots';

const NOW = 1_700_000_000_000;

function bot(overrides: Partial<BotProfile> = {}): BotProfile {
  return {
    id: 'b1',
    name: 'Triage',
    persona: '',
    kind: 'assistant',
    provider: 'openai',
    model: 'gpt-5',
    dir: '/p',
    thread_id: 't-bot',
    max_turns: null,
    enabled: true,
    created_at_ms: 0,
    updated_at_ms: 0,
    last_run_at_ms: null,
    avatar: 'nova-idle',
    memory_enabled: false,
    memory_notes: '',
    permission_level: 'ask',
    allowed_tools: [],
    denied_tools: [],
    ...overrides,
  };
}

beforeEach(() => {
  localStorage.clear();
  botListMock.mockReset();
  crewSummaryMock.mockReset();
  crewSummaryMock.mockImplementation((_dir: string, _thread: string, seenAt: number) =>
    Promise.resolve({
      text: 'Sorted the bug queue',
      ts: NOW,
      unread: seenAt >= NOW ? 0 : 2,
    }),
  );
  openBotThreadMock.mockClear();
  openMainWindowMock.mockClear();
  useAgentWindowStore.setState({
    view: 'home',
    openConversationId: null,
    crewBotId: null,
    split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
    navStack: [{ view: 'home', conversationId: null }],
    navIndex: 0,
    sessions: [],
    pending: [],
    closedThreadIds: [],
  });
  useStore.setState({
    slidePanelOpen: false,
    slidePanelTabs: [],
    slidePanelActiveTab: null,
  });
});

afterEach(() => {
  cleanup();
});

describe('rail crew notifications', () => {
  it('shows only avatars with unread badges for active crew members', async () => {
    botListMock.mockResolvedValue([
      bot(),
      bot({ id: 'b2', name: 'Docs', provider: null, model: null, thread_id: null, dir: '/q' }),
    ]);

    render(<Rail groups={[]} flat={[]} loading={false} />);

    const button = await screen.findByRole('button', { name: /^Triage,.*2 unread/ });
    expect(button).toBeVisible();
    expect(button.querySelector('.haw-crew-badge')?.textContent).toBe('2');
    expect(screen.queryByRole('button', { name: /Docs/ })).toBeNull();
    expect(screen.getAllByText(/Crew/).length).toBeGreaterThan(0);
  });

  it('shows "Nothing going on here" when there are no notifications', async () => {
    botListMock.mockResolvedValue([
      bot({ thread_id: null, last_run_at_ms: null }),
    ]);

    render(<Rail groups={[]} flat={[]} loading={false} />);

    expect(await screen.findByText('Nothing going on here')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Triage/ })).toBeNull();
  });

  it('counts working bots independently from other sessions and supports collapse', async () => {
    botListMock.mockResolvedValue([bot()]);
    const flat = ['t-bot', 'other', 'recent'].map((id, index) => ({
      sessionId: id, threadId: id, sessionIds: [id], dir: '/p', title: id,
      status: index < 2 ? 'running' as const : 'completed' as const,
      startedAtMs: index, running: index < 2,
    }));
    render(<Rail groups={[]} flat={flat} loading={false} />);
    const toggle = await screen.findByRole('button', { name: /Crew.*1 working/ });
    expect(screen.getByRole('button', { name: /Triage.*running/ })).toBeVisible();
    expect(screen.getByRole('region', { name: 'History' })).toBeInTheDocument();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('button', { name: /Triage/ })).toBeNull();
    fireEvent.click(toggle);
    expect(screen.getByRole('button', { name: 'Add crew member' })).toBeVisible();
  });

  it('clicking a crew notification opens the Bots tab and clears its badge', async () => {
    botListMock.mockResolvedValue([bot()]);

    render(<Rail groups={[]} flat={[]} loading={false} />);

    const button = await screen.findByRole('button', { name: /^Triage,.*2 unread/ });
    fireEvent.click(button);

    expect(openBotThreadMock).not.toHaveBeenCalled();
    expect(useAgentWindowStore.getState().view).toBe('bots');
    expect(useAgentWindowStore.getState().crewBotId).toBe('b1');
    // A seen, finished agent drops out of the Crew strip entirely, so the
    // notification (and its unread badge) is gone.
    await waitFor(() =>
      expect(screen.queryByRole('button', { name: /^Triage,/ })).toBeNull(),
    );
  });

  it('opens a threadless bot notification in the Bots tab', async () => {
    botListMock.mockResolvedValue([bot({ thread_id: null, last_run_at_ms: NOW })]);

    render(<Rail groups={[]} flat={[]} loading={false} />);

    fireEvent.click(await screen.findByRole('button', { name: /Triage/ }));

    expect(openBotThreadMock).not.toHaveBeenCalled();
    expect(useAgentWindowStore.getState().view).toBe('bots');
    expect(useAgentWindowStore.getState().crewBotId).toBe('b1');
    expect(useStore.getState().slidePanelActiveTab).toBeNull();
    expect(openMainWindowMock).not.toHaveBeenCalled();
  });

  it('opens creation directly with zero bots', async () => {
    botListMock.mockResolvedValue([]);

    render(<Rail groups={[]} flat={[]} loading={false} />);

    await waitFor(() => expect(botListMock).toHaveBeenCalled());
    expect(screen.getByText('Nothing going on here')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Add crew member' }));
    expect(await screen.findByLabelText('Crew member name')).toBeInTheDocument();
  });

  it('renders the persisted bot avatar after refresh', async () => {
    botListMock.mockResolvedValue([bot({ avatar: 'prism-idle' })]);

    render(<Rail groups={[]} flat={[]} loading={false} />);

    const button = await screen.findByRole('button', { name: /^Triage/ });
    expect(button.querySelector('img')).toHaveAttribute('src', '/bots/prism-idle.webp');
    expect(button.querySelector('img')).toHaveAttribute('width', '44');
  });

  it('animates a working bot avatar when its thread is running', async () => {
    botListMock.mockResolvedValue([bot({ avatar: 'nova-idle' })]);
    const flat = [{
      sessionId: 's-bot', threadId: 't-bot', sessionIds: ['s-bot'], dir: '/p', mode: 'general',
      title: 'Session run', status: 'running' as const, startedAtMs: 1, running: true,
    }];

    render(<Rail groups={[]} flat={flat} loading={false} />);

    const button = await screen.findByRole('button', { name: /^Triage,.*running/ });
    expect(button.querySelector('img')).toHaveAttribute('src', '/bots/nova-working.webp');
    expect(button).toHaveAttribute('data-running', 'true');
  });

  it('stays silent and intact when bot_list is unavailable', async () => {
    botListMock.mockRejectedValue(new Error('bot_list unavailable'));

    render(<Rail groups={[]} flat={[]} loading={false} />);

    await waitFor(() => expect(botListMock).toHaveBeenCalled());
    expect(screen.getByRole('button', { name: 'Manage crew' })).toBeInTheDocument();
    expect(screen.getByText('History')).toBeInTheDocument();
    expect(screen.getByText('Nothing going on here')).toBeInTheDocument();
  });
});
