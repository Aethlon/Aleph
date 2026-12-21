import { invoke } from '../transport';

/**
 * Crew collaboration surface: rooms, room messages, artifacts and group goals.
 *
 * Domain logic lives in the Rust `crew_collab` module; this module is only the
 * typed boundary over the Tauri commands.
 */

export interface CrewRoom {
  id: string;
  name: string;
  topic?: string | null;
  dir?: string | null;
  member_bot_ids?: string[];
  members?: string[];
  created_at_ms?: number | null;
  updated_at_ms?: number | null;
}

export interface CrewRoomCreateInput {
  name: string;
  topic?: string;
  dir?: string;
  memberBotIds?: string[];
}

export function crewRoomCreate(input: CrewRoomCreateInput): Promise<CrewRoom> {
  return invoke<CrewRoom>('crew_room_create', {
    name: input.name,
    topic: input.topic ?? '',
    dir: input.dir ?? '',
    memberBotIds: input.memberBotIds ?? [],
  });
}

export function crewRoomList(dir: string): Promise<CrewRoom[]> {
  return invoke<CrewRoom[]>('crew_room_list', { dir });
}

export function crewRoomAddMember(
  roomId: string,
  botId: string,
): Promise<boolean> {
  return invoke<boolean>('crew_room_add_member', { roomId, botId });
}

export interface CrewRoomMessage {
  id?: string;
  room_id?: string;
  from_bot_id?: string | null;
  from_name?: string | null;
  to_bot_id?: string | null;
  from?: string | null;
  to?: string | null;
  kind?: string | null;
  content: string;
  artifact_id?: string | null;
  wake?: boolean;
  created_at_ms?: number | null;
  read_at_ms?: number | null;
}

export interface CrewMessageResult {
  message: CrewRoomMessage;
  room_id: string;
  wake_requested: boolean;
  status: string;
  bot_id?: string | null;
  session_id?: string | null;
  thread_id?: string | null;
  error?: string | null;
}

export function crewRoomMessages(
  roomId: string,
  limit = 50,
): Promise<CrewRoomMessage[]> {
  return invoke<CrewRoomMessage[]>('crew_room_messages', { roomId, limit });
}

export interface CrewMessageSendInput {
  roomId: string;
  fromBotId: string;
  toBotId?: string | null;
  content: string;
  wake?: boolean;
}

export function crewMessageSend(
  input: CrewMessageSendInput,
): Promise<CrewMessageResult> {
  return invoke<CrewMessageResult>('crew_message_send', {
    roomId: input.roomId,
    fromBotId: input.fromBotId,
    toBotId: input.toBotId ?? null,
    content: input.content,
    wake: input.wake ?? false,
  });
}

export interface CrewArtifact {
  id?: string;
  bot_id?: string | null;
  room_id?: string | null;
  thread_id?: string | null;
  title: string;
  kind?: string | null;
  content: string;
  path?: string | null;
  provenance?: string | null;
  created_at_ms?: number | null;
  updated_at_ms?: number | null;
}

export interface CrewArtifactCreateInput {
  botId?: string | null;
  roomId?: string | null;
  title: string;
  kind?: string;
  content: string;
  provenance?: string | null;
}

export function crewArtifactCreate(
  input: CrewArtifactCreateInput,
): Promise<CrewArtifact> {
  return invoke<CrewArtifact>('crew_artifact_create', {
    botId: input.botId ?? null,
    roomId: input.roomId ?? null,
    title: input.title,
    kind: input.kind ?? 'note',
    content: input.content,
    provenance: input.provenance ?? 'manual',
  });
}

export function crewArtifactList(
  botId: string | null,
  roomId: string | null = null,
  limit = 50,
): Promise<CrewArtifact[]> {
  return invoke<CrewArtifact[]>('crew_artifact_list', {
    botId,
    roomId,
    limit,
  });
}

export interface CrewGroupGoal {
  id?: string;
  room_id?: string;
  goal: string;
  definition_of_done?: string[];
  created_by?: string | null;
  status?: string | null;
  created_at_ms?: number | null;
  updated_at_ms?: number | null;
}

export interface CrewGroupGoalCreateInput {
  roomId: string;
  goal: string;
  /** The backend stores a list; a string is split into non-empty lines. */
  definitionOfDone: string | string[];
  createdBy?: string | null;
}

export function crewGroupGoalCreate(
  input: CrewGroupGoalCreateInput,
): Promise<CrewGroupGoal> {
  const definitionOfDone = Array.isArray(input.definitionOfDone)
    ? input.definitionOfDone
    : input.definitionOfDone
      .split(/\r?\n/)
      .map((item) => item.trim())
      .filter(Boolean);
  return invoke<CrewGroupGoal>('crew_group_goal_create', {
    roomId: input.roomId,
    goal: input.goal,
    definitionOfDone,
    createdBy: input.createdBy ?? null,
  });
}

export function crewGroupGoalList(roomId: string): Promise<CrewGroupGoal[]> {
  return invoke<CrewGroupGoal[]>('crew_group_goal_list', { roomId });
}
