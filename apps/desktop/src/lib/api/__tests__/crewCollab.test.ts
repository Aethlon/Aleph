import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  crewArtifactCreate,
  crewArtifactList,
  crewGroupGoalCreate,
  crewGroupGoalList,
  crewMessageSend,
  crewRoomAddMember,
  crewRoomCreate,
  crewRoomList,
  crewRoomMessages,
} from '../crewCollab';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('crewCollab api', () => {
  it('creates, lists and adds members to rooms', async () => {
    await crewRoomCreate({
      name: 'Release triage',
      topic: 'Ship blockers',
      dir: 'C:/work/haru',
      memberBotIds: ['bot-1', 'bot-2'],
    });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_room_create', {
      name: 'Release triage',
      topic: 'Ship blockers',
      dir: 'C:/work/haru',
      memberBotIds: ['bot-1', 'bot-2'],
    });

    await crewRoomCreate({ name: 'Minimal' });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_room_create', {
      name: 'Minimal',
      topic: '',
      dir: '',
      memberBotIds: [],
    });

    await crewRoomList('C:/work/haru');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_room_list', { dir: 'C:/work/haru' });

    await crewRoomAddMember('room-1', 'bot-2');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_room_add_member', {
      roomId: 'room-1',
      botId: 'bot-2',
    });
  });

  it('lists room messages and sends a message with optional recipient and wake', async () => {
    await crewRoomMessages('room-1', 20);
    expect(invokeMock).toHaveBeenLastCalledWith('crew_room_messages', {
      roomId: 'room-1',
      limit: 20,
    });

    await crewMessageSend({
      roomId: 'room-1',
      fromBotId: 'bot-1',
      toBotId: 'bot-2',
      content: 'ship it',
      wake: true,
    });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_message_send', {
      roomId: 'room-1',
      fromBotId: 'bot-1',
      toBotId: 'bot-2',
      content: 'ship it',
      wake: true,
    });

    await crewMessageSend({
      roomId: 'room-1',
      fromBotId: 'bot-1',
      content: 'hello room',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_message_send', {
      roomId: 'room-1',
      fromBotId: 'bot-1',
      toBotId: null,
      content: 'hello room',
      wake: false,
    });
  });

  it('creates and lists artifacts', async () => {
    await crewArtifactCreate({
      botId: 'bot-1',
      roomId: 'room-1',
      title: 'Release checklist',
      kind: 'report',
      content: 'All green',
      provenance: 'user',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_artifact_create', {
      botId: 'bot-1',
      roomId: 'room-1',
      title: 'Release checklist',
      kind: 'report',
      content: 'All green',
      provenance: 'user',
    });

    await crewArtifactCreate({ botId: 'bot-1', title: 'Note', content: 'Body' });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_artifact_create', {
      botId: 'bot-1',
      roomId: null,
      title: 'Note',
      kind: 'note',
      content: 'Body',
      provenance: 'manual',
    });

    await crewArtifactList('bot-1', null, 25);
    expect(invokeMock).toHaveBeenLastCalledWith('crew_artifact_list', {
      botId: 'bot-1',
      roomId: null,
      limit: 25,
    });

    await crewArtifactList(null, 'room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_artifact_list', {
      botId: null,
      roomId: 'room-1',
      limit: 50,
    });
  });

  it('creates and lists group goals with a definition-of-done list', async () => {
    await crewGroupGoalCreate({
      roomId: 'room-1',
      goal: 'Ship the release',
      definitionOfDone: 'Tests pass\nChangelog is written',
      createdBy: 'bot-1',
    });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_group_goal_create', {
      roomId: 'room-1',
      goal: 'Ship the release',
      definitionOfDone: ['Tests pass', 'Changelog is written'],
      createdBy: 'bot-1',
    });

    await crewGroupGoalCreate({
      roomId: 'room-1',
      goal: 'Another goal',
      definitionOfDone: ['One', 'Two'],
    });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_group_goal_create', {
      roomId: 'room-1',
      goal: 'Another goal',
      definitionOfDone: ['One', 'Two'],
      createdBy: null,
    });

    await crewGroupGoalList('room-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_group_goal_list', { roomId: 'room-1' });
  });
});
