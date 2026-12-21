import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewRoom, CrewRoomDetail, CrewRoomEvent, CrewRoomMember } from '../../../lib/api/crewRooms';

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

const collab = vi.hoisted(() => ({
  crewRoomCreate: vi.fn(),
}));

vi.mock('../../../lib/api/crewCollab', () => collab);

import RoomsWorkspace from '../RoomsWorkspace';

const NOW = 1_700_000_000_000;

const MEMBER: CrewRoomMember = {
  room_id: 'room-dead',
  bot_id: 'bot-1',
  name: 'Nova',
  role: 'lead',
  status: 'active',
  joined_at_ms: NOW,
};

function makeRoom(over: Partial<CrewRoom> = {}): CrewRoom {
  return {
    id: 'room-dead',
    name: 'Ended room',
    objective: 'Wrap up the release',
    kind: 'general',
    status: 'cancelled',
    workspace_dir: 'C:/work/proj',
    worktree_dir: null,
    branch: null,
    lead_bot_id: 'bot-1',
    progress: 40,
    latest_update: null,
    created_at_ms: NOW - 10_000,
    updated_at_ms: NOW - 1_000,
    ended_at_ms: NOW - 500,
    members_count: 1,
    active_agents: 0,
    tasks_total: 0,
    tasks_done: 0,
    blockers_count: 0,
    ...over,
  };
}

function makeEvent(id: string, over: Partial<CrewRoomEvent> = {}): CrewRoomEvent {
  return {
    id,
    room_id: 'room-dead',
    task_id: null,
    bot_id: null,
    kind: 'message',
    message: id,
    detail_json: null,
    created_at_ms: NOW - 5000,
    ...over,
  };
}

function makeDetail(room: CrewRoom, over: Partial<CrewRoomDetail> = {}): CrewRoomDetail {
  return {
    room,
    members: [{ ...MEMBER, room_id: room.id }],
    tasks: [],
    events: [makeEvent('ev-1', { message: 'Last words' })],
    verifications: [],
    changes: [],
    artifacts: [],
    ...over,
  };
}

const GROUP_DEAD = makeRoom({ id: 'room-dead', name: 'Ended room' });
const DM_DEAD = makeRoom({ id: 'room-dm-dead', name: 'direct:bot-1:user' });
const FRESH_DM = makeRoom({
  id: 'room-fresh',
  name: 'direct:bot-1:user',
  status: 'running',
  ended_at_ms: null,
});

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  api.roomList.mockResolvedValue([GROUP_DEAD, DM_DEAD, FRESH_DM]);
  api.roomGet.mockImplementation((id: string) => {
    if (id === 'room-fresh') return Promise.resolve(makeDetail(FRESH_DM));
    if (id === 'room-dm-dead') return Promise.resolve(makeDetail(DM_DEAD));
    return Promise.resolve(makeDetail(GROUP_DEAD));
  });
  api.roomSendMessage.mockResolvedValue(makeEvent('ev-sent'));
  collab.crewRoomCreate.mockResolvedValue({ id: 'room-fresh', name: 'direct:bot-1:user' });
});

describe('deactivated room', () => {
  it('replaces the composer with a compact state and opens the create-room flow', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-dead" />);

    expect(await screen.findByText('Room deactivated')).toBeInTheDocument();
    expect(screen.getByText('This room has ended, so new messages cannot be answered here.')).toBeInTheDocument();
    // No way to type or send into the dead room.
    expect(screen.queryByLabelText('Message')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Send message' })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'New room' }));
    expect(screen.getByRole('dialog', { name: 'New room' })).toBeInTheDocument();
  });

  it('starts a fresh direct chat with the same member from a deactivated DM', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-dm-dead" />);

    expect(await screen.findByRole('heading', { name: 'Nova' })).toBeInTheDocument();
    expect(screen.getByText('Room deactivated')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Start a new chat' }));

    await waitFor(() =>
      expect(collab.crewRoomCreate).toHaveBeenCalledWith({
        name: 'direct:bot-1:user',
        topic: 'Direct messages',
        dir: 'C:/work/proj',
        memberBotIds: ['bot-1'],
      }),
    );
    await waitFor(() => expect(api.roomGet).toHaveBeenCalledWith('room-fresh'));
    expect(await screen.findByText('New chat started.')).toBeInTheDocument();
    // The fresh room is live again, so the deactivated state is gone.
    await waitFor(() => expect(screen.queryByText('Room deactivated')).toBeNull());
  });

  it('keeps the composer in a room that is still running', async () => {
    render(<RoomsWorkspace initialRoomId="room-fresh" />);

    expect(await screen.findByLabelText('Message')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Send message' })).toBeInTheDocument();
    expect(screen.queryByText('Room deactivated')).toBeNull();
  });
});
