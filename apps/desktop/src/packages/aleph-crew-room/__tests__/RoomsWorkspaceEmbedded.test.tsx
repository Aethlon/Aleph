import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewRoom, CrewRoomDetail, CrewRoomEvent, CrewRoomMember, CrewRoomTask } from '../../../lib/api/crewRooms';

const api = vi.hoisted(() => ({
  roomList: vi.fn(),
  roomGet: vi.fn(),
  roomCreate: vi.fn(),
  roomUpdate: vi.fn(),
  roomSendMessage: vi.fn(),
  roomDelegate: vi.fn(),
  roomTaskCreate: vi.fn(),
  roomTaskUpdate: vi.fn(),
  roomVerify: vi.fn(),
  roomComplete: vi.fn(),
  roomCancel: vi.fn(),
  roomChangesRefresh: vi.fn(),
  roomEvents: vi.fn(),
  roomTasks: vi.fn(),
  roomArtifacts: vi.fn(),
}));

vi.mock('../../../lib/api/crewRooms', () => api);

const bus = vi.hoisted(() => ({
  handlers: new Map<string, (payload: unknown) => void>(),
}));

vi.mock('../../../lib/transport', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/transport')>();
  return {
    ...actual,
    listen: (name: string, handler: (payload: unknown) => void) => {
      bus.handlers.set(name, handler);
      return Promise.resolve(() => {
        bus.handlers.delete(name);
      });
    },
  };
});

import RoomsWorkspace from '../RoomsWorkspace';

const NOW = 1_700_000_000_000;

function makeRoom(over: Partial<CrewRoom> = {}): CrewRoom {
  return {
    id: 'room-idle',
    name: 'Idle room',
    objective: 'Keep the chat quiet',
    kind: 'general',
    status: 'completed',
    workspace_dir: 'C:/work/proj',
    worktree_dir: null,
    branch: 'main',
    lead_bot_id: 'bot-1',
    progress: 100,
    latest_update: null,
    created_at_ms: NOW - 10_000,
    updated_at_ms: NOW - 1_000,
    ended_at_ms: NOW - 500,
    members_count: 2,
    active_agents: 0,
    tasks_total: 0,
    tasks_done: 0,
    blockers_count: 0,
    ...over,
  };
}

const IDLE_ROOM = makeRoom();
const ACTIVE_ROOM = makeRoom({
  id: 'room-active',
  name: 'Active room',
  status: 'running',
  progress: 40,
  ended_at_ms: null,
  active_agents: 1,
});

const MEMBERS: CrewRoomMember[] = [
  {
    room_id: 'room-idle',
    bot_id: 'bot-1',
    name: 'Nova',
    role: 'lead',
    status: 'active',
    joined_at_ms: NOW - 9000,
  },
  {
    room_id: 'room-idle',
    bot_id: 'bot-2',
    name: 'Ember',
    role: 'worker',
    status: 'idle',
    joined_at_ms: NOW - 8000,
  },
];

function makeEvent(id: string, over: Partial<CrewRoomEvent> = {}): CrewRoomEvent {
  return {
    id,
    room_id: 'room-idle',
    task_id: null,
    bot_id: null,
    kind: 'message',
    message: id,
    detail_json: null,
    created_at_ms: NOW - 5000,
    ...over,
  };
}

function makeTask(id: string, over: Partial<CrewRoomTask> = {}): CrewRoomTask {
  return {
    id,
    room_id: 'room-idle',
    parent_id: null,
    title: id,
    prompt: `Prompt for ${id}`,
    status: 'running',
    assigned_bot_id: 'bot-1',
    depends_on: [],
    priority: null,
    session_id: null,
    thread_id: null,
    result: null,
    evidence: null,
    error: null,
    created_at_ms: NOW - 8000,
    updated_at_ms: NOW - 2000,
    started_at_ms: NOW - 4000,
    ended_at_ms: null,
    ...over,
  };
}

function makeDetail(over: Partial<CrewRoomDetail> = {}): CrewRoomDetail {
  return {
    room: IDLE_ROOM,
    members: MEMBERS,
    tasks: [],
    events: [],
    verifications: [],
    changes: [],
    artifacts: [],
    ...over,
  };
}

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  bus.handlers.clear();
  api.roomList.mockResolvedValue([IDLE_ROOM, ACTIVE_ROOM]);
  api.roomGet.mockImplementation((id: string) =>
    Promise.resolve(id === ACTIVE_ROOM.id ? makeDetail({ room: ACTIVE_ROOM }) : makeDetail()),
  );
  api.roomSendMessage.mockResolvedValue(makeEvent('ev-sent'));
});

afterEach(() => {
  cleanup();
  bus.handlers.clear();
  vi.restoreAllMocks();
});

describe('RoomsWorkspace embedded', () => {
  it('opens as a compact chat and keeps management behind Room details', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-idle" />);

    expect(await screen.findByRole('heading', { name: 'Idle room' })).toBeInTheDocument();
    // Embedded: no duplicate room rail, no tab strip, just the chat.
    expect(screen.queryByRole('heading', { name: 'Rooms' })).toBeNull();
    expect(screen.queryByRole('tablist', { name: 'Room views' })).toBeNull();
    expect(screen.getByRole('region', { name: 'Conversation' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Room details' }));
    expect(screen.getByRole('tablist', { name: 'Room views' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Overview' })).toHaveAttribute('aria-selected', 'true');

    await user.click(screen.getByRole('tab', { name: 'Conversation' }));
    expect(screen.queryByRole('tablist', { name: 'Room views' })).toBeNull();
    expect(screen.getByRole('region', { name: 'Conversation' })).toBeInTheDocument();
  });

  it('resolves a raw direct-room id into the member identity', async () => {
    const dmRoom = makeRoom({
      id: 'room-dm',
      name: 'direct:bot-8fd1fb36-cc82-467d-80cf-470cbf3e7285:user',
      status: 'running',
      ended_at_ms: null,
    });
    const dmMember: CrewRoomMember = {
      room_id: 'room-dm',
      bot_id: 'bot-8fd1fb36-cc82-467d-80cf-470cbf3e7285',
      name: 'Nova',
      role: 'lead',
      status: 'active',
      joined_at_ms: NOW,
    };
    api.roomGet.mockResolvedValue(makeDetail({ room: dmRoom, members: [dmMember] }));

    render(<RoomsWorkspace initialRoomId="room-dm" />);

    const heading = await screen.findByRole('heading', { name: 'Nova' });
    expect(heading.closest('.haru-room-chat-identity')).not.toBeNull();
    expect(screen.getByText('Lead · active')).toBeInTheDocument();
    expect(screen.queryByText(/direct:bot-/)).toBeNull();
  });

  it('omits the You label on own messages and gives timestamps a machine-readable time', async () => {
    api.roomGet.mockResolvedValue(
      makeDetail({
        events: [
          makeEvent('ev-own', {
            kind: 'message',
            bot_id: null,
            message: 'My note',
            detail_json: '{"from":"user"}',
            created_at_ms: NOW,
          }),
          makeEvent('ev-bot', {
            kind: 'message',
            bot_id: 'bot-1',
            message: 'Nova note',
            created_at_ms: NOW + 60_000,
          }),
        ],
      }),
    );
    render(<RoomsWorkspace initialRoomId="room-idle" />);

    expect(await screen.findByText('My note')).toBeInTheDocument();
    expect(screen.queryByText('You')).toBeNull();
    expect(screen.getByText('Nova')).toBeInTheDocument();

    const times = Array.from(document.querySelectorAll('time.haru-room-message-time'));
    expect(times).toHaveLength(2);
    expect(times[0]).toHaveAttribute('dateTime', new Date(NOW).toISOString());
    expect(times[1]).toHaveAttribute('dateTime', new Date(NOW + 60_000).toISOString());
  });

  it('renders a mirrored bot message as received, never as the user', async () => {
    api.roomGet.mockResolvedValue(
      makeDetail({
        events: [
          makeEvent('ev-bot', {
            kind: 'message',
            bot_id: null,
            detail_json: '{"from":"Nova"}',
            message: 'Mirrored note',
            created_at_ms: NOW,
          }),
          makeEvent('ev-user', {
            kind: 'message',
            bot_id: null,
            detail_json: '{"from":"user"}',
            message: 'My take',
            created_at_ms: NOW + 1000,
          }),
          makeEvent('ev-unknown', {
            kind: 'message',
            bot_id: null,
            detail_json: null,
            message: 'No author',
            created_at_ms: NOW + 2000,
          }),
        ],
      }),
    );
    render(<RoomsWorkspace initialRoomId="room-idle" />);

    const mirrored = await screen.findByText('Mirrored note');
    expect(mirrored.closest('li')).toHaveAttribute('data-own', 'false');
    expect(mirrored.closest('li')).toHaveTextContent('Nova');

    const own = screen.getByText('My take');
    expect(own.closest('li')).toHaveAttribute('data-own', 'true');

    const unknown = screen.getByText('No author');
    expect(unknown.closest('li')).toHaveAttribute('data-own', 'false');
    expect(unknown.closest('li')).toHaveTextContent('Unknown');
  });

  it('renders the send control as an icon button', async () => {
    render(<RoomsWorkspace initialRoomId="room-idle" />);
    const send = await screen.findByRole('button', { name: 'Send message' });
    expect(send).toHaveClass('haru-room-send');
    expect(send.textContent).toBe('');
  });

  it('pins the transcript to the newest row but respects scrollback', async () => {
    const user = userEvent.setup();
    api.roomGet.mockResolvedValue(
      makeDetail({
        events: [
          makeEvent('ev-1', { message: 'First', created_at_ms: NOW - 6000 }),
          makeEvent('ev-2', { message: 'Second', created_at_ms: NOW - 5000 }),
        ],
      }),
    );
    render(<RoomsWorkspace initialRoomId="room-idle" />);

    const thread = await screen.findByRole('log', { name: 'Room conversation' });
    Object.defineProperty(thread, 'scrollHeight', { configurable: true, value: 1000 });
    Object.defineProperty(thread, 'clientHeight', { configurable: true, value: 300 });

    // At the bottom: a new row follows the bottom.
    thread.scrollTop = 700;
    await act(async () => {
      thread.dispatchEvent(new Event('scroll'));
    });
    api.roomGet.mockResolvedValue(
      makeDetail({
        events: [
          makeEvent('ev-1', { message: 'First', created_at_ms: NOW - 6000 }),
          makeEvent('ev-2', { message: 'Second', created_at_ms: NOW - 5000 }),
          makeEvent('ev-3', { message: 'Third', created_at_ms: NOW - 4000 }),
        ],
      }),
    );
    await act(async () => {
      bus.handlers.get('room.updated')?.({ room_id: 'room-idle' });
    });
    expect(await screen.findByText('Third')).toBeInTheDocument();
    expect(thread.scrollTop).toBe(1000);

    // Reading scrollback: the next row must not yank the reader down.
    thread.scrollTop = 0;
    await act(async () => {
      thread.dispatchEvent(new Event('scroll'));
    });
    const jump = screen.getByRole('button', { name: 'Jump to latest' });
    api.roomGet.mockResolvedValue(
      makeDetail({
        events: [
          makeEvent('ev-1', { message: 'First', created_at_ms: NOW - 6000 }),
          makeEvent('ev-2', { message: 'Second', created_at_ms: NOW - 5000 }),
          makeEvent('ev-3', { message: 'Third', created_at_ms: NOW - 4000 }),
          makeEvent('ev-4', { message: 'Fourth', created_at_ms: NOW - 3000 }),
        ],
      }),
    );
    await act(async () => {
      bus.handlers.get('room.updated')?.({ room_id: 'room-idle' });
    });
    expect(await screen.findByText('Fourth')).toBeInTheDocument();
    expect(thread.scrollTop).toBe(0);

    await user.click(jump);
    expect(thread.scrollTop).toBe(1000);
    expect(screen.queryByRole('button', { name: 'Jump to latest' })).toBeNull();
  });

  it('shows reply pending and failure as lightweight rows', async () => {
    api.roomGet.mockResolvedValue(
      makeDetail({
        events: [
          makeEvent('ev-1', { kind: 'message', bot_id: 'bot-1', message: 'On it', created_at_ms: NOW - 6000 }),
          makeEvent('ev-2', {
            kind: 'reply.started',
            bot_id: 'bot-1',
            message: 'Nova is replying…',
            created_at_ms: NOW - 5000,
          }),
          makeEvent('ev-3', {
            kind: 'reply.started',
            bot_id: 'bot-2',
            message: 'Ember is replying…',
            created_at_ms: NOW - 4000,
          }),
          makeEvent('ev-4', {
            kind: 'reply.failed',
            bot_id: 'bot-2',
            message: 'Could not start a reply: boom',
            created_at_ms: NOW - 3000,
          }),
        ],
      }),
    );
    render(<RoomsWorkspace initialRoomId="room-idle" />);

    expect(await screen.findByText('Nova is replying…')).toBeInTheDocument();
    expect(screen.getByText('Could not start a reply: boom')).toBeInTheDocument();
    // A failed reply supersedes its pending row.
    expect(screen.queryByText('Ember is replying…')).toBeNull();
    expect(screen.getByRole('alert')).toHaveTextContent('Could not start a reply: boom');
    // Lifecycle rows are attributable: the known bot's avatar sits on both.
    expect(
      screen.getByText('Nova is replying…').closest('li')?.querySelector('.haru-room-status-avatar img'),
    ).not.toBeNull();
    expect(
      screen.getByText('Could not start a reply: boom').closest('li')?.querySelector('.haru-room-status-avatar img'),
    ).not.toBeNull();
  });

  it('shows an avatar for bot replies only, with a fallback for unlisted bots', async () => {
    api.roomGet.mockResolvedValue(
      makeDetail({
        events: [
          makeEvent('ev-bot', { kind: 'message', bot_id: 'bot-1', message: 'Nova here', created_at_ms: NOW }),
          makeEvent('ev-stranger', {
            kind: 'message',
            bot_id: 'bot-404',
            message: 'Ghost here',
            created_at_ms: NOW + 1000,
          }),
          makeEvent('ev-mirror', {
            kind: 'message',
            bot_id: null,
            detail_json: '{"from":"Nova"}',
            message: 'Mirrored note',
            created_at_ms: NOW + 2000,
          }),
          makeEvent('ev-user', {
            kind: 'message',
            bot_id: null,
            detail_json: '{"from":"user"}',
            message: 'Mine',
            created_at_ms: NOW + 3000,
          }),
        ],
      }),
    );
    render(<RoomsWorkspace initialRoomId="room-idle" />);
    await screen.findByText('Nova here');

    const rowFor = (text: string) => screen.getByText(text).closest('li') as HTMLElement;
    expect(rowFor('Nova here').querySelector('.haru-room-message-avatar img')).not.toBeNull();
    // An unlisted bot still gets BotAvatar's deterministic fallback.
    expect(rowFor('Ghost here').querySelector('.haru-room-message-avatar img')).not.toBeNull();
    expect(rowFor('Mirrored note').querySelector('.haru-room-message-avatar img')).not.toBeNull();
    // The user's own message has no avatar.
    expect(rowFor('Mine').querySelector('.haru-room-message-avatar')).toBeNull();
  });

  it('targets a member through the @mention picker', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-idle" />);

    const input = await screen.findByLabelText('Message');
    await user.type(input, '@Em');
    const menu = screen.getByRole('listbox', { name: 'Mention a member' });
    const option = within(menu).getByRole('option', { name: /Ember/ });
    expect(option).toHaveAttribute('aria-selected', 'true');
    expect(within(menu).queryByRole('option', { name: /Nova/ })).toBeNull();

    await user.keyboard('{Enter}');
    expect(input).toHaveValue('@Ember ');
    const target = screen.getByText('Ember').closest('.haru-room-target');
    expect(target).not.toBeNull();

    await user.click(screen.getByRole('button', { name: 'Send message' }));
    await waitFor(() => expect(api.roomSendMessage).toHaveBeenCalledWith('room-idle', '@Ember'));
  });

  it('moves the mention selection with the arrow keys', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-idle" />);

    const input = await screen.findByLabelText('Message');
    await user.type(input, '@');
    expect(screen.getByRole('option', { name: /Nova/ })).toHaveAttribute('aria-selected', 'true');
    await user.keyboard('{ArrowDown}');
    expect(screen.getByRole('option', { name: /Ember/ })).toHaveAttribute('aria-selected', 'true');
    await user.keyboard('{Enter}');
    expect(input).toHaveValue('@Ember ');
  });

  it('does not poll an idle conversation, and polls while the room moves', async () => {
    const idleSpy = vi.spyOn(window, 'setInterval');
    const idle = render(<RoomsWorkspace initialRoomId="room-idle" />);
    await screen.findByRole('heading', { name: 'Idle room' });
    expect(idleSpy.mock.calls.filter(([, ms]) => ms === 3000)).toHaveLength(0);
    idle.unmount();
    idleSpy.mockRestore();

    const activeSpy = vi.spyOn(window, 'setInterval');
    api.roomGet.mockResolvedValue(makeDetail({ room: ACTIVE_ROOM, tasks: [makeTask('task-1')] }));
    const active = render(<RoomsWorkspace initialRoomId="room-active" />);
    await screen.findByRole('heading', { name: 'Active room' });
    await waitFor(() => expect(activeSpy.mock.calls.filter(([, ms]) => ms === 3000).length).toBeGreaterThan(0));
    active.unmount();
    activeSpy.mockRestore();
  });

  it('reloads the open room from backend updates instead of waiting for a poll', async () => {
    render(<RoomsWorkspace initialRoomId="room-idle" />);
    await screen.findByRole('heading', { name: 'Idle room' });
    expect(api.roomGet).toHaveBeenCalledTimes(1);
    expect(bus.handlers.has('room.updated')).toBe(true);
    expect(bus.handlers.has('room.task.updated')).toBe(true);

    api.roomGet.mockResolvedValue(makeDetail({ events: [makeEvent('ev-live', { message: 'Live update' })] }));
    await act(async () => {
      bus.handlers.get('room.updated')?.({ room_id: 'room-idle' });
    });
    expect(await screen.findByText('Live update')).toBeInTheDocument();
    expect(api.roomGet.mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  it('returns to the chat from the details work view', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-idle" />);
    await screen.findByRole('heading', { name: 'Idle room' });

    await user.click(screen.getByRole('button', { name: 'Room details' }));
    expect(screen.getByRole('tablist', { name: 'Room views' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Back to chat' }));

    expect(await screen.findByRole('region', { name: 'Conversation' })).toBeInTheDocument();
  });

  it('groups secondary views behind an accessible More menu', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-idle" />);
    await screen.findByRole('heading', { name: 'Idle room' });
    await user.click(screen.getByRole('button', { name: 'Room details' }));

    const tablist = screen.getByRole('tablist', { name: 'Room views' });
    expect(within(tablist).getAllByRole('tab')).toHaveLength(4);
    expect(within(tablist).queryByRole('tab', { name: 'Activity' })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'More room views' }));
    const menu = await screen.findByRole('menu', { name: 'More room views' });
    expect(within(menu).getAllByRole('menuitemradio')).toHaveLength(4);
    await user.click(within(menu).getByRole('menuitemradio', { name: /Activity/ }));

    expect(screen.getByRole('tab', { name: 'Activity' })).toHaveAttribute('aria-selected', 'true');
  });

  it('hides Cancel for a cancelled room and offers Resume instead', async () => {
    const user = userEvent.setup();
    const cancelled = makeRoom({
      id: 'room-cancelled',
      name: 'Cancelled room',
      status: 'cancelled',
      ended_at_ms: NOW,
    });
    api.roomGet.mockResolvedValue(makeDetail({ room: cancelled }));
    render(<RoomsWorkspace initialRoomId="room-cancelled" />);
    await screen.findByRole('heading', { name: 'Cancelled room' });

    await user.click(screen.getByRole('button', { name: 'Room details' }));
    expect(screen.getByRole('button', { name: 'Resume' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'More room actions' }));
    const menu = await screen.findByRole('menu', { name: 'More room actions' });
    expect(within(menu).queryByText(/Cancel room/)).toBeNull();
    expect(within(menu).getByRole('menuitem', { name: /Complete room/ })).toHaveAttribute('aria-disabled', 'true');
    expect(within(menu).getByRole('menuitem', { name: /Refresh/ })).toBeInTheDocument();
  });

  it('keeps Cancel in the overflow for a live room', async () => {
    const user = userEvent.setup();
    api.roomGet.mockResolvedValue(makeDetail({ room: ACTIVE_ROOM }));
    render(<RoomsWorkspace initialRoomId="room-active" />);
    await screen.findByRole('heading', { name: 'Active room' });

    await user.click(screen.getByRole('button', { name: 'Room details' }));
    await user.click(screen.getByRole('button', { name: 'More room actions' }));
    const menu = await screen.findByRole('menu', { name: 'More room actions' });
    expect(within(menu).getByRole('menuitem', { name: /Cancel room/ })).toBeInTheDocument();
  });

  it('shows a legible overview with members, tasks and actionable blockers', async () => {
    const user = userEvent.setup();
    api.roomGet.mockResolvedValue(
      makeDetail({
        tasks: [
          makeTask('task-1', {
            title: 'Write tests',
            status: 'completed',
            assigned_bot_id: 'bot-2',
          }),
          makeTask('task-2', {
            title: 'Fix build',
            status: 'blocked',
            assigned_bot_id: 'bot-1',
          }),
        ],
      }),
    );
    render(<RoomsWorkspace initialRoomId="room-idle" />);
    await screen.findByRole('heading', { name: 'Idle room' });
    await user.click(screen.getByRole('button', { name: 'Room details' }));

    const overview = screen.getByRole('tabpanel');
    expect(within(overview).getByRole('region', { name: 'Members' })).toBeInTheDocument();
    expect(within(overview).getByRole('region', { name: 'Tasks' })).toBeInTheDocument();
    expect(within(overview).getByRole('region', { name: 'Blockers' })).toBeInTheDocument();
    expect(within(overview).getByText('Write tests')).toBeInTheDocument();
    expect(within(overview).getAllByText('Ember').length).toBeGreaterThan(0);
    // The old summary cards are gone; progress lives once, in the header.
    expect(within(overview).queryByText('Active agents')).toBeNull();
    expect(within(overview).queryByText('Progress')).toBeNull();

    await user.click(within(overview).getByRole('button', { name: 'Review tasks' }));
    expect(screen.getByRole('tab', { name: 'Tasks' })).toHaveAttribute('aria-selected', 'true');
  });
});
