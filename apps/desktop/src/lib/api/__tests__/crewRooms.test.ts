import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  roomArtifacts,
  roomCancel,
  roomChangesRefresh,
  roomComplete,
  roomCreate,
  roomDelegate,
  roomEvents,
  roomGet,
  roomList,
  roomSendMessage,
  roomSettingsUpdate,
  roomTaskCreate,
  roomTaskUpdate,
  roomTasks,
  roomUpdate,
  roomVerify,
} from '../crewRooms';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('crewRooms api', () => {
  it('creates, lists, gets and updates rooms', async () => {
    await roomCreate({
      name: 'Release room',
      objective: 'Ship the release',
      kind: 'release',
      workspace_dir: 'C:/work/haru',
      lead_bot_id: 'bot-1',
      member_bot_ids: ['bot-1', 'bot-2'],
      create_worktree: true,
      base_branch: 'main',
      auto_plan: true,
      auto_start: false,
    });
    expect(invokeMock).toHaveBeenLastCalledWith('room_create', {
      input: {
        name: 'Release room',
        objective: 'Ship the release',
        kind: 'release',
        workspace_dir: 'C:/work/haru',
        lead_bot_id: 'bot-1',
        member_bot_ids: ['bot-1', 'bot-2'],
        create_worktree: true,
        base_branch: 'main',
        auto_plan: true,
        auto_start: false,
      },
    });

    await roomList({ workspaceDir: 'C:/work/haru', status: 'running', query: 'release', limit: 20 });
    expect(invokeMock).toHaveBeenLastCalledWith('room_list', {
      workspaceDir: 'C:/work/haru',
      status: 'running',
      query: 'release',
      limit: 20,
    });

    await roomList();
    expect(invokeMock).toHaveBeenLastCalledWith('room_list', {
      workspaceDir: undefined,
      status: undefined,
      query: undefined,
      limit: undefined,
    });

    await roomGet('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_get', { roomId: 'room-1' });

    await roomUpdate('room-1', { name: 'Renamed', status: 'paused' });
    expect(invokeMock).toHaveBeenLastCalledWith('room_update', {
      roomId: 'room-1',
      patch: { name: 'Renamed', status: 'paused' },
    });
  });

  it('sends messages, delegates, completes and cancels rooms', async () => {
    await roomSendMessage('room-1', 'hello room');
    expect(invokeMock).toHaveBeenLastCalledWith('room_send_message', {
      roomId: 'room-1',
      content: 'hello room',
      fromBotId: null,
    });

    await roomSendMessage('room-1', 'from lead', 'bot-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_send_message', {
      roomId: 'room-1',
      content: 'from lead',
      fromBotId: 'bot-1',
    });

    await roomDelegate('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_delegate', { roomId: 'room-1' });

    await roomComplete('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_complete', { roomId: 'room-1', force: false });

    await roomComplete('room-1', true);
    expect(invokeMock).toHaveBeenLastCalledWith('room_complete', { roomId: 'room-1', force: true });

    await roomCancel('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_cancel', { roomId: 'room-1' });
  });

  it('creates and updates tasks', async () => {
    await roomTaskCreate('room-1', {
      title: 'Add tests',
      prompt: 'Write unit tests for the parser',
      assigned_bot_id: 'bot-2',
      depends_on: ['task-1'],
      priority: 'high',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('room_task_create', {
      roomId: 'room-1',
      input: {
        title: 'Add tests',
        prompt: 'Write unit tests for the parser',
        assigned_bot_id: 'bot-2',
        depends_on: ['task-1'],
        priority: 'high',
      },
    });

    await roomTaskUpdate('room-1', 'task-2', { status: 'done', assigned_bot_id: 'bot-3' });
    expect(invokeMock).toHaveBeenLastCalledWith('room_task_update', {
      roomId: 'room-1',
      taskId: 'task-2',
      patch: { status: 'done', assigned_bot_id: 'bot-3' },
    });

    await roomTasks('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_tasks', { roomId: 'room-1' });
  });

  it('records verification and reads room sub-resources', async () => {
    await roomVerify('room-1', {
      kind: 'test',
      status: 'passed',
      summary: 'All tests pass',
      evidence: 'vitest run: 42 passed',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('room_verify', {
      roomId: 'room-1',
      kind: 'test',
      status: 'passed',
      summary: 'All tests pass',
      evidence: 'vitest run: 42 passed',
      taskId: null,
    });

    await roomVerify('room-1', {
      kind: 'review',
      status: 'pending',
      summary: 'Needs review',
      taskId: 'task-1',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('room_verify', {
      roomId: 'room-1',
      kind: 'review',
      status: 'pending',
      summary: 'Needs review',
      evidence: null,
      taskId: 'task-1',
    });

    await roomChangesRefresh('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_changes_refresh', { roomId: 'room-1' });

    await roomEvents('room-1', 50);
    expect(invokeMock).toHaveBeenLastCalledWith('room_events', { roomId: 'room-1', limit: 50 });

    await roomEvents('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_events', {
      roomId: 'room-1',
      limit: undefined,
    });

    await roomArtifacts('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_artifacts', { roomId: 'room-1' });
  });

  it('updates and clears the room provider/model override', async () => {
    await roomSettingsUpdate('room-1', { provider: 'opencode', model: 'cat-jam-free' });
    expect(invokeMock).toHaveBeenLastCalledWith('room_settings_update', {
      roomId: 'room-1',
      provider: 'opencode',
      model: 'cat-jam-free',
    });

    await roomSettingsUpdate('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('room_settings_update', {
      roomId: 'room-1',
      provider: null,
      model: null,
    });
  });
});
