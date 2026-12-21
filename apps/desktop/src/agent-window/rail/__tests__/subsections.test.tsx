import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';

const { roomListMock } = vi.hoisted(() => ({
  roomListMock: vi.fn(),
}));

vi.mock('../../../lib/api/crewRooms', () => ({
  roomList: roomListMock,
}));

vi.mock('../../../lib/api/bots', () => ({
  botList: vi.fn().mockResolvedValue([]),
  botCreate: vi.fn(),
  botUpdate: vi.fn(),
  botDelete: vi.fn(),
  botRun: vi.fn(),
  botTasks: vi.fn().mockResolvedValue([]),
  botCancelTask: vi.fn().mockResolvedValue(true),
  botRetryTask: vi.fn(),
}));

vi.mock('../../conversations/useConversations', () => ({
  refreshConversations: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('../../../lib/api/harness', () => ({
  harnessThreadDelete: vi.fn(),
}));

import Rail from '../Rail';
import { useAgentWindowStore } from '../../agentStore';
import { useHaruStore } from '../../../store/haruStore';
import { botList } from '../../../lib/api/bots';
import type { ConversationItem } from '../../conversations/useConversations';
import type { CrewRoom } from '../../../lib/api/crewRooms';

const NOW = 1_700_000_000_000;

function conversation(over: Partial<ConversationItem> & Pick<ConversationItem, 'threadId' | 'title'>): ConversationItem {
  return {
    sessionId: `s-${over.threadId}`,
    sessionIds: [`s-${over.threadId}`],
    dir: '/p',
    status: 'completed',
    startedAtMs: 1,
    running: false,
    ...over,
  };
}

function room(id: string, over: Partial<CrewRoom> = {}): CrewRoom {
  return {
    id,
    name: id,
    objective: 'Objective',
    kind: 'feature',
    status: 'running',
    workspace_dir: 'C:/alpha',
    progress: 50,
    latest_update: null,
    created_at_ms: NOW,
    updated_at_ms: NOW,
    members_count: 2,
    active_agents: 1,
    tasks_total: 2,
    tasks_done: 1,
    blockers_count: 0,
    ...over,
  };
}

const projectItem = conversation({
  threadId: 't-project',
  title: 'Project work',
  dir: 'C:/alpha',
  mode: 'agent',
});
const generalChat = conversation({
  threadId: 't-general',
  title: 'General chat',
  dir: '.',
  mode: 'general',
});
const scratchChat = conversation({
  threadId: 't-scratch',
  title: 'Scratch chat',
  dir: 'C:/scratch',
});

/** Row titles in DOM order inside the one History list. */
function historyTitles(): (string | null)[] {
  const history = screen.getByRole('region', { name: 'History' });
  return Array.from(history.querySelectorAll('.haw-rail-conv-title')).map((el) => el.textContent);
}

beforeEach(() => {
  localStorage.clear();
  vi.mocked(botList).mockResolvedValue([]);
  roomListMock.mockReset();
  roomListMock.mockResolvedValue([
    room('room-1', {
      name: 'Release room',
      objective: 'Ship v1',
      status: 'running',
      members_count: 2,
      active_agents: 1,
    }),
    room('room-2', {
      name: 'Docs room',
      objective: 'Write docs',
      status: 'completed',
      members_count: 1,
      active_agents: 0,
      updated_at_ms: NOW - 10_000,
    }),
  ]);
  useAgentWindowStore.setState({
    view: 'dashboard',
    openConversationId: null,
    openRoomId: null,
    settingsOpen: false,
    split: { active: false, ratio: 0.5, secondaryConversationId: null, focusedPane: 'primary' },
    navStack: [{ view: 'dashboard', conversationId: null }],
    navIndex: 0,
    sessions: [],
    pending: [],
    closedThreadIds: [],
  });
  useHaruStore.setState({
    projects: [
      {
        id: 'p1',
        name: 'Alpha',
        path: 'C:/alpha',
        added_at: 1,
        last_opened_at: 1,
      },
    ],
    currentProject: null,
    selectedProject: null,
  });
});

afterEach(() => {
  cleanup();
});

describe('rail history list', () => {
  it('shows only project sessions and message threads under History (no crew rooms)', async () => {
    render(<Rail groups={[]} flat={[projectItem, generalChat, scratchChat]} loading={false} />);

    expect(screen.getByText('History')).toBeInTheDocument();
    const history = screen.getByRole('region', { name: 'History' });
    expect(screen.getAllByRole('region', { name: 'History' })).toHaveLength(1);

    const projectButton = within(history).getByRole('button', { name: /^Project work/ });
    expect(projectButton.closest('.haw-rail-conv')).toHaveClass('haw-rail-conv--project');
    expect(projectButton.querySelector('.haw-rail-project-icon')?.textContent).toBe('A');

    const generalButton = within(history).getByRole('button', { name: /^General chat/ });
    expect(generalButton.closest('.haw-rail-conv')).toHaveClass('haw-rail-conv--chat');
    expect(generalButton.querySelector('.haw-rail-chat-bubble')).not.toBeNull();
    expect(within(history).getByRole('button', { name: /^Scratch chat/ })).toBeInTheDocument();

    // Crew rooms stay in the Crew screen and never appear in History.
    await waitFor(() => expect(roomListMock).toHaveBeenCalledWith({}));
    expect(within(history).queryByText('Release room')).toBeNull();
    expect(within(history).queryByText('Docs room')).toBeNull();
    expect(history.querySelector('.haw-rail-conv--room')).toBeNull();
  });

  it('orders project sessions and chat threads newest first', async () => {
    render(
      <Rail
        groups={[]}
        flat={[
          conversation({ threadId: 't-new', title: 'Newest project', dir: 'C:/alpha', mode: 'agent', startedAtMs: NOW - 1_000 }),
          conversation({ threadId: 't-mid', title: 'Middle chat', dir: 'C:/scratch', startedAtMs: NOW - 3_000 }),
          conversation({ threadId: 't-old', title: 'Oldest chat', dir: '.', mode: 'general', startedAtMs: NOW - 5_000 }),
        ]}
        loading={false}
      />,
    );

    expect(historyTitles()).toEqual(['Newest project', 'Middle chat', 'Oldest chat']);
  });

  it('keeps a running session pinned above newer history on desktop', async () => {
    render(
      <Rail
        groups={[]}
        flat={[
          conversation({ threadId: 't-running', title: 'Running session', startedAtMs: NOW - 10_000, running: true }),
          conversation({ threadId: 't-idle', title: 'Idle session', startedAtMs: NOW - 1_000 }),
        ]}
        loading={false}
      />,
    );

    expect(historyTitles()[0]).toBe('Running session');
    const session = screen.getByRole('button', { name: /^Running session/ });
    expect(session.querySelector('.haru-lattice[data-status="working"]')).toBeInTheDocument();
    expect(session.querySelector('.haw-run-live')).toBeNull();
  });

  it('filters past sessions in the search panel', async () => {
    render(<Rail groups={[]} flat={[projectItem, generalChat, scratchChat]} loading={false} />);
    fireEvent.click(screen.getByRole('button', { name: 'Search sessions' }));
    const panel = screen.getByRole('dialog', { name: 'Search sessions' });
    const search = within(panel).getByRole('searchbox', { name: 'Search sessions' });
    await within(panel).findByRole('option', { name: /^Release room/ });

    fireEvent.change(search, { target: { value: 'General' } });
    expect(within(panel).queryByRole('option', { name: /^Project work/ })).toBeNull();
    expect(within(panel).getByRole('option', { name: /^General chat/ })).toBeInTheDocument();
    expect(within(panel).queryByRole('option', { name: /^Scratch chat/ })).toBeNull();
    expect(within(panel).queryByRole('option', { name: /Release room/ })).toBeNull();

    fireEvent.change(search, { target: { value: 'Release' } });
    expect(within(panel).queryByRole('option', { name: /^General chat/ })).toBeNull();
    expect(within(panel).getByRole('option', { name: /^Release room/ })).toBeInTheDocument();

    fireEvent.change(search, { target: { value: 'zzzz' } });
    expect(within(panel).getByText('No matching sessions')).toBeInTheDocument();
    fireEvent.keyDown(search, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Search sessions' })).toBeNull());
    await waitFor(() => expect(screen.getByRole('button', { name: 'Search sessions' })).toHaveFocus());
  });

  it('hides a crew icon from the Crew strip once its update has been opened', async () => {
    vi.mocked(botList).mockResolvedValue([
      {
        id: 'bh-instruments',
        name: 'bh-instruments',
        persona: '',
        kind: 'research',
        provider: null,
        model: null,
        dir: 'C:/alpha',
        thread_id: null,
        max_turns: null,
        enabled: true,
        created_at_ms: NOW,
        updated_at_ms: NOW,
        last_run_at_ms: NOW,
        avatar: 'crew-purple-scientist',
        memory_enabled: true,
        memory_notes: '',
        permission_level: 'edits',
        allowed_tools: [],
        denied_tools: [],
      },
    ]);
    roomListMock.mockResolvedValue([]);
    render(<Rail groups={[]} flat={[]} loading={false} />);

    const icon = await screen.findByRole('button', { name: /^bh-instruments, session default, 1 unread/ });
    fireEvent.click(icon);
    await waitFor(() => expect(screen.queryByRole('button', { name: /^bh-instruments,/ })).toBeNull());
    vi.mocked(botList).mockResolvedValue([]);
  });

  it('opens a room notification in the Crew screen room chat', async () => {
    roomListMock.mockResolvedValue([
      room('room-1', {
        name: 'Release room',
        latest_update: 'Room finished.',
        status: 'completed',
        active_agents: 0,
      }),
    ]);
    render(<Rail groups={[]} flat={[]} loading={false} />);

    const roomIcon = await screen.findByRole('button', { name: 'Release room, 1 unread' });
    fireEvent.click(roomIcon);
    await waitFor(() => expect(useAgentWindowStore.getState().view).toBe('bots'));
    expect(useAgentWindowStore.getState().openRoomId).toBe('room-1');
    expect(useAgentWindowStore.getState().crewBotId).toBeNull();
  });

  it('has no dedicated Rooms nav tab; rooms live in the Crew screen', async () => {
    render(<Rail groups={[]} flat={[]} loading={false} />);
    expect(screen.queryByRole('button', { name: 'Rooms' })).toBeNull();
  });
});