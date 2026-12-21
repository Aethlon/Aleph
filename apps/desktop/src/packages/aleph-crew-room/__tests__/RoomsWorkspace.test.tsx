import { beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type {
  CrewRoom,
  CrewRoomChange,
  CrewRoomDetail,
  CrewRoomEvent,
  CrewRoomMember,
  CrewRoomTask,
  CrewRoomVerification,
} from '../../../lib/api/crewRooms';
import type { ArtifactDetail } from '../../../lib/api/artifacts';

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

import RoomsWorkspace from '../RoomsWorkspace';
import { useAgentWindowStore } from '../../../agent-window/agentStore';
import { useAgentPrefs } from '../../../agent-window/prefs';
import { useHaruStore } from '../../../store/haruStore';

const NOW = 1_700_000_000_000;

function makeRoom(id: string, over: Partial<CrewRoom> = {}): CrewRoom {
  return {
    id,
    name: id,
    objective: 'Objective',
    kind: 'feature',
    status: 'running',
    workspace_dir: 'C:/work/proj',
    worktree_dir: null,
    branch: 'main',
    lead_bot_id: 'bot-1',
    progress: 50,
    latest_update: null,
    created_at_ms: NOW - 10_000,
    updated_at_ms: NOW - 1_000,
    ended_at_ms: null,
    members_count: 2,
    active_agents: 1,
    tasks_total: 0,
    tasks_done: 0,
    blockers_count: 0,
    ...over,
  };
}

function makeMember(over: Partial<CrewRoomMember> = {}): CrewRoomMember {
  return {
    room_id: 'room-1',
    bot_id: 'bot-1',
    name: 'Nova',
    role: 'lead',
    status: 'active',
    joined_at_ms: NOW - 9000,
    ...over,
  };
}

function makeTask(id: string, over: Partial<CrewRoomTask> = {}): CrewRoomTask {
  return {
    id,
    room_id: 'room-1',
    parent_id: null,
    title: id,
    prompt: `Prompt for ${id}`,
    status: 'pending',
    assigned_bot_id: null,
    depends_on: [],
    priority: null,
    session_id: null,
    thread_id: null,
    result: null,
    evidence: null,
    error: null,
    created_at_ms: NOW - 8000,
    updated_at_ms: NOW - 2000,
    started_at_ms: null,
    ended_at_ms: null,
    ...over,
  };
}

function makeEvent(id: string, over: Partial<CrewRoomEvent> = {}): CrewRoomEvent {
  return {
    id,
    room_id: 'room-1',
    task_id: null,
    bot_id: null,
    kind: 'message',
    message: id,
    detail_json: null,
    created_at_ms: NOW - 5000,
    ...over,
  };
}

function makeVerification(id: string, over: Partial<CrewRoomVerification> = {}): CrewRoomVerification {
  return {
    id,
    room_id: 'room-1',
    task_id: null,
    kind: 'test',
    status: 'passed',
    summary: 'Tests pass',
    evidence: null,
    created_at_ms: NOW - 4000,
    ...over,
  };
}

function makeChange(id: string, over: Partial<CrewRoomChange> = {}): CrewRoomChange {
  return {
    id,
    room_id: 'room-1',
    task_id: null,
    file_path: 'src/app.ts',
    action: 'modified',
    additions: 12,
    deletions: 3,
    conflict: false,
    created_at_ms: NOW - 3000,
    ...over,
  };
}

function makeArtifact(id: string, title: string): ArtifactDetail {
  return {
    id,
    project_dir: 'C:/work/proj',
    session_id: null,
    agent_id: null,
    title,
    type: 'document',
    renderer: 'markdown',
    version: 2,
    created_at_ms: NOW - 5000,
    updated_at_ms: NOW - 2000,
    read_only: false,
    source: '# Notes',
    state: {},
    dependencies: [],
    permissions: [],
    references: null,
    versions_count: 2,
  };
}

const ROOMS: CrewRoom[] = [
  makeRoom('room-1', {
    name: 'Release room',
    objective: 'Ship the release safely',
    kind: 'release',
    status: 'running',
    progress: 60,
    latest_update: 'Nova is running tests',
    tasks_total: 3,
    tasks_done: 1,
    blockers_count: 1,
  }),
  makeRoom('room-2', { name: 'Blocked room', status: 'blocked', progress: 25 }),
  makeRoom('room-3', { name: 'Done room', status: 'completed', progress: 100 }),
  makeRoom('room-4', { name: 'Failed room', status: 'failed', progress: 40 }),
  makeRoom('room-5', { name: 'Verifying room', status: 'verifying', progress: 90 }),
];

function makeDetail(room: CrewRoom, over: Partial<CrewRoomDetail> = {}): CrewRoomDetail {
  return {
    room,
    members: [
      makeMember({ room_id: room.id }),
      makeMember({ room_id: room.id, bot_id: 'bot-2', name: 'Ember', role: 'worker', status: 'idle' }),
    ],
    tasks: [
      makeTask('task-1', {
        room_id: room.id,
        title: 'Write tests',
        prompt: 'Write unit tests for the parser',
        status: 'completed',
        assigned_bot_id: 'bot-2',
      }),
      makeTask('task-2', {
        room_id: room.id,
        title: 'Fix build',
        prompt: 'Fix the failing build step',
        status: 'running',
        assigned_bot_id: 'bot-1',
        depends_on: ['task-1'],
        result: 'Build fixed',
        evidence: 'build log: ok',
      }),
      makeTask('task-3', {
        room_id: room.id,
        title: 'Review docs',
        prompt: 'Review the release notes',
        status: 'blocked',
        assigned_bot_id: 'bot-2',
        depends_on: ['task-2'],
        error: 'Waiting for build',
      }),
    ],
    events: [
      makeEvent('ev-1', {
        room_id: room.id,
        kind: 'message',
        bot_id: 'bot-1',
        message: 'Kicking off the release',
        created_at_ms: NOW - 40_000,
      }),
      makeEvent('ev-2', {
        room_id: room.id,
        kind: 'system',
        bot_id: null,
        message: 'Room created',
        created_at_ms: NOW - 50_000,
      }),
      makeEvent('ev-3', {
        room_id: room.id,
        kind: 'task_started',
        bot_id: 'bot-1',
        task_id: 'task-2',
        message: 'Started Fix build',
        created_at_ms: NOW - 30_000,
      }),
    ],
    verifications: [
      makeVerification('ver-1', {
        room_id: room.id,
        task_id: 'task-1',
        kind: 'test',
        status: 'passed',
        summary: 'Unit tests pass',
        evidence: 'vitest: 12 passed',
      }),
    ],
    changes: [
      makeChange('ch-1', {
        room_id: room.id,
        task_id: 'task-2',
        file_path: 'src/app.ts',
        action: 'modified',
        additions: 12,
        deletions: 3,
      }),
    ],
    artifacts: [makeArtifact('art-1', 'Release checklist')],
    ...over,
  };
}

const DETAILS: Record<string, CrewRoomDetail> = {
  'room-1': makeDetail(ROOMS[0]),
  'room-2': makeDetail(ROOMS[1]),
  'room-3': makeDetail(ROOMS[2], { tasks: [], events: [], verifications: [], changes: [], artifacts: [] }),
  'room-4': makeDetail(ROOMS[3]),
  'room-5': makeDetail(ROOMS[4]),
};

const CREATED_ROOM = makeRoom('room-new', {
  name: 'New feature room',
  objective: 'Build a thing',
  kind: 'feature',
  status: 'running',
  progress: 10,
});
const CREATED_DETAIL = makeDetail(CREATED_ROOM, {
  tasks: [],
  events: [],
  verifications: [],
  changes: [],
  artifacts: [],
});

function resetStores() {
  useHaruStore.setState({ projects: [], currentProject: null, selectedProject: null });
  useAgentPrefs.setState({ lastProjectPath: null });
  useAgentWindowStore.setState({
    view: 'rooms',
    openConversationId: null,
    navStack: [{ view: 'rooms', conversationId: null }],
    navIndex: 0,
  });
}

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  resetStores();
  api.roomList.mockResolvedValue(ROOMS);
  api.roomGet.mockImplementation((id: string) => {
    if (id === CREATED_ROOM.id) return Promise.resolve(CREATED_DETAIL);
    return Promise.resolve(DETAILS[id] ?? makeDetail(makeRoom(id)));
  });
  api.roomCreate.mockResolvedValue(CREATED_DETAIL);
  api.roomUpdate.mockResolvedValue(ROOMS[0]);
  api.roomSendMessage.mockResolvedValue(
    makeEvent('ev-4', { kind: 'message', bot_id: null, message: 'Ship it', created_at_ms: NOW }),
  );
  api.roomDelegate.mockResolvedValue(makeDetail(makeRoom('room-1', { ...ROOMS[0], active_agents: 2 })));
  api.roomTaskCreate.mockImplementation((_roomId: string, input: Record<string, unknown>) =>
    Promise.resolve(
      makeTask('task-new', {
        title: String(input.title ?? ''),
        prompt: String(input.prompt ?? ''),
        assigned_bot_id: (input.assigned_bot_id as string | null) ?? null,
        depends_on: (input.depends_on as string[]) ?? [],
        priority: (input.priority as string | null) ?? null,
      }),
    ),
  );
  api.roomTaskUpdate.mockImplementation((_roomId: string, taskId: string, patch: Partial<CrewRoomTask>) =>
    Promise.resolve({ ...makeTask(taskId), ...patch }),
  );
  api.roomVerify.mockResolvedValue(DETAILS['room-1']);
  api.roomComplete.mockResolvedValue({ ...ROOMS[0], status: 'completed', progress: 100 });
  api.roomCancel.mockResolvedValue({ ...ROOMS[0], status: 'cancelled' });
  api.roomChangesRefresh.mockResolvedValue(DETAILS['room-1'].changes);
});

async function selectRoom(name = 'Release room') {
  const row = await screen.findByRole('button', { name: new RegExp(`^${name}`) });
  await userEvent.setup().click(row);
  await screen.findByRole('heading', { name });
}

describe('RoomsWorkspace', () => {
  it('filters the room list by search and status chips', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace projectDir="C:/work/proj" />);

    expect(await screen.findByRole('button', { name: /^Release room/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Blocked room/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Done room/ })).toBeInTheDocument();
    expect(api.roomList).toHaveBeenCalledWith({});

    const search = screen.getByRole('searchbox', { name: 'Search rooms' });
    await user.type(search, 'Blocked');
    expect(screen.getByRole('button', { name: /^Blocked room/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Release room/ })).toBeNull();

    await user.clear(search);
    await user.click(screen.getByRole('button', { name: 'Completed' }));
    expect(screen.getByRole('button', { name: 'Completed' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: /^Done room/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Release room/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'Failed' }));
    expect(screen.getByRole('button', { name: /^Failed room/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /^Done room/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'All' }));
    expect(screen.getByRole('button', { name: /^Verifying room/ })).toBeInTheDocument();
  });

  it('creates a room, refreshes the list and selects the new room', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace projectDir="C:/work/proj" />);
    await screen.findByRole('button', { name: /^Release room/ });

    await user.click(screen.getByRole('button', { name: 'New room' }));
    const dialog = screen.getByRole('dialog', { name: 'New room' });
    await user.type(within(dialog).getByLabelText('Room name'), 'New feature room');
    await user.type(within(dialog).getByLabelText('Room objective'), 'Build a thing');
    await user.selectOptions(within(dialog).getByLabelText('Room kind'), 'feature');
    await user.click(within(dialog).getByRole('checkbox', { name: 'Create worktree' }));
    await user.click(within(dialog).getByRole('button', { name: 'Create room' }));

    await waitFor(() => expect(api.roomCreate).toHaveBeenCalledTimes(1));
    expect(api.roomCreate).toHaveBeenCalledWith({
      name: 'New feature room',
      objective: 'Build a thing',
      kind: 'feature',
      workspace_dir: 'C:/work/proj',
      create_worktree: true,
      auto_plan: true,
    });
    expect(await screen.findByRole('heading', { name: 'New feature room' })).toBeInTheDocument();
    expect(api.roomList).toHaveBeenCalledTimes(2);
    expect(screen.getByText('Room created.')).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'New room' })).toBeNull());
  });

  it('renders overview, tasks, activity and artifacts tabs', async () => {
    const user = userEvent.setup();
    render(
      <RoomsWorkspace
        projectDir="C:/work/proj"
        onOpenArtifacts={() => useAgentWindowStore.getState().setView('prototype')}
      />,
    );
    await selectRoom();

    expect(screen.getByRole('tab', { name: 'Overview' })).toHaveAttribute('aria-selected', 'true');
    const overview = screen.getByRole('tabpanel');
    expect(within(overview).getByText('Ship the release safely')).toBeInTheDocument();
    expect(within(overview).getByText('Nova is running tests')).toBeInTheDocument();
    expect(within(overview).getByText('Write tests')).toBeInTheDocument();
    expect(within(overview).getAllByText('Ember').length).toBeGreaterThan(0);

    await user.click(screen.getByRole('tab', { name: 'Tasks' }));
    expect(screen.getByRole('tab', { name: 'Tasks' })).toHaveAttribute('aria-selected', 'true');
    const taskList = screen.getByRole('list', { name: 'Room tasks' });
    expect(within(taskList).getByText('Write tests')).toBeInTheDocument();
    expect(within(taskList).getByText('Fix build')).toBeInTheDocument();
    expect(within(taskList).getByText('Review docs')).toBeInTheDocument();
    expect(within(taskList).getByText('Depends on Write tests')).toBeInTheDocument();

    await user.click(within(taskList).getByText('Fix build').closest('button')!);
    expect(screen.getByRole('region', { name: 'Task details' })).toBeInTheDocument();
    expect(screen.getByText('Fix the failing build step')).toBeInTheDocument();
    expect(screen.getByText('Build fixed')).toBeInTheDocument();
    await user.selectOptions(screen.getByLabelText('Task status'), 'completed');
    await waitFor(() =>
      expect(api.roomTaskUpdate).toHaveBeenCalledWith('room-1', 'task-2', {
        status: 'completed',
      }),
    );

    await user.click(screen.getByRole('button', { name: 'More room views' }));
    await user.click(await screen.findByRole('menuitemradio', { name: /Activity/ }));
    const activity = screen.getByRole('list', { name: 'Room activity' });
    const activityItems = within(activity).getAllByRole('listitem');
    expect(activityItems[0]).toHaveTextContent('Started Fix build');
    expect(activityItems[1]).toHaveTextContent('Kicking off the release');
    expect(activityItems[2]).toHaveTextContent('Room created');

    await user.click(screen.getByRole('button', { name: 'More room views' }));
    await user.click(await screen.findByRole('menuitemradio', { name: /Artifacts/ }));
    expect(screen.getByText('Release checklist')).toBeInTheDocument();
    expect(screen.getByText('Document')).toBeInTheDocument();
    expect(screen.getByText('markdown')).toBeInTheDocument();
    expect(screen.getByText('v2')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /Open Artifacts/ }));
    expect(useAgentWindowStore.getState().view).toBe('prototype');
  });

  it('sends a conversation message and refreshes the room detail', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace projectDir="C:/work/proj" />);
    await selectRoom();
    await user.click(screen.getByRole('tab', { name: 'Conversation' }));

    expect(screen.getByText('Kicking off the release')).toBeInTheDocument();
    expect(screen.getByText('Room created')).toBeInTheDocument();
    expect(screen.queryByText('Started Fix build')).toBeNull();
    expect(screen.getByText('System')).toBeInTheDocument();

    const updatedDetail = makeDetail(ROOMS[0], {
      events: [
        ...DETAILS['room-1'].events,
        makeEvent('ev-4', {
          kind: 'message',
          bot_id: null,
          message: 'Ship it',
          detail_json: '{"from":"user"}',
          created_at_ms: NOW,
        }),
      ],
    });
    api.roomGet.mockResolvedValue(updatedDetail);

    const input = screen.getByLabelText('Message');
    await user.type(input, 'Ship it');
    await user.click(screen.getByRole('button', { name: 'Send message' }));

    await waitFor(() => expect(api.roomSendMessage).toHaveBeenCalledWith('room-1', 'Ship it'));
    expect(api.roomGet).toHaveBeenCalledWith('room-1');
    const own = await screen.findByText('Ship it');
    expect(own).toBeInTheDocument();
    // Own messages are marked by alignment, not a "You" label.
    expect(own.closest('li')).toHaveAttribute('data-own', 'true');
    expect(screen.queryByText('You')).toBeNull();
    expect(input).toHaveValue('');
  });

  it('delegates and resumes rooms', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace projectDir="C:/work/proj" />);
    await selectRoom();

    await user.click(screen.getByRole('button', { name: 'Delegate' }));
    await waitFor(() => expect(api.roomDelegate).toHaveBeenCalledWith('room-1'));
    expect(await screen.findByText('Room delegated.')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /^Done room/ }));
    await screen.findByRole('heading', { name: 'Done room' });
    expect(screen.getByRole('button', { name: 'Resume' })).toBeInTheDocument();
  });

  it('shows the complete gate error and records a verification', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace projectDir="C:/work/proj" />);
    await selectRoom();

    api.roomComplete.mockRejectedValueOnce(new Error('Gate blocked: 1 blocker and verification pending'));
    await user.click(screen.getByRole('button', { name: 'More room actions' }));
    await user.click(await screen.findByRole('menuitem', { name: /Complete room/ }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Gate blocked: 1 blocker and verification pending');
    expect(api.roomComplete).toHaveBeenCalledWith('room-1');

    await user.click(screen.getByRole('button', { name: 'More room views' }));
    await user.click(await screen.findByRole('menuitemradio', { name: /Verification/ }));
    expect(screen.getByText('Unit tests pass')).toBeInTheDocument();
    expect(screen.getByText('vitest: 12 passed')).toBeInTheDocument();

    const newVerification = makeVerification('ver-2', {
      kind: 'build',
      status: 'passed',
      summary: 'Build passes',
      evidence: 'npm run build',
      created_at_ms: NOW + 1000,
    });
    const updatedDetail = makeDetail(ROOMS[0], {
      verifications: [newVerification, ...DETAILS['room-1'].verifications],
    });
    api.roomVerify.mockResolvedValue(updatedDetail);
    api.roomGet.mockResolvedValue(updatedDetail);

    await user.selectOptions(screen.getByLabelText('Verification kind'), 'build');
    await user.selectOptions(screen.getByLabelText('Verification status'), 'passed');
    await user.type(screen.getByLabelText('Verification summary'), 'Build passes');
    await user.type(screen.getByLabelText('Verification evidence'), 'npm run build');
    await user.click(screen.getByRole('button', { name: 'Record verification' }));

    await waitFor(() =>
      expect(api.roomVerify).toHaveBeenCalledWith('room-1', {
        kind: 'build',
        status: 'passed',
        summary: 'Build passes',
        evidence: 'npm run build',
      }),
    );
    expect(await screen.findByText('Verification recorded.')).toBeInTheDocument();
    expect(screen.getByText('Build passes')).toBeInTheDocument();
  });

  it('cancels the room and refreshes changes', async () => {
    const user = userEvent.setup();
    render(<RoomsWorkspace projectDir="C:/work/proj" />);
    await selectRoom();

    await user.click(screen.getByRole('button', { name: 'More room actions' }));
    await user.click(await screen.findByRole('menuitem', { name: /Cancel room/ }));
    await waitFor(() => expect(api.roomCancel).toHaveBeenCalledWith('room-1'));
    expect(await screen.findByText('Room cancelled.')).toBeInTheDocument();
    expect(screen.getByText('Deactivated')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'More room views' }));
    await user.click(await screen.findByRole('menuitemradio', { name: /Changes/ }));
    expect(screen.getByText('src/app.ts')).toBeInTheDocument();
    expect(screen.getByText('+12')).toBeInTheDocument();
    expect(screen.getByText('-3')).toBeInTheDocument();
    const refreshed = [makeChange('ch-2', { file_path: 'src/new.ts', action: 'added', additions: 4, deletions: 0 })];
    api.roomChangesRefresh.mockResolvedValueOnce(refreshed);
    await user.click(screen.getByRole('button', { name: 'Refresh changes' }));
    await waitFor(() => expect(api.roomChangesRefresh).toHaveBeenCalledWith('room-1'));
    expect(await screen.findByText('src/new.ts')).toBeInTheDocument();
  });
});
