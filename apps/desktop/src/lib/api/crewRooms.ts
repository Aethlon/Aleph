import { invoke } from '../transport';
import type { ArtifactDetail } from './artifacts';

/**
 * Crew rooms backend contract.
 *
 * One typed boundary over the `room_*` Tauri commands. Command arguments are
 * camelCase (Tauri's convention); records use the backend's snake_case wire
 * fields. Domain logic and state transitions live in the Rust room module.
 */

export interface CrewRoom {
  is_direct?: boolean;
  id: string;
  name: string;
  objective: string;
  kind: string;
  status: string;
  workspace_dir: string;
  worktree_dir?: string | null;
  branch?: string | null;
  lead_bot_id?: string | null;
  progress: number;
  latest_update?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
  ended_at_ms?: number | null;
  members_count: number;
  active_agents: number;
  tasks_total: number;
  tasks_done: number;
  blockers_count: number;
  /** Optional provider override for this room's agent runs. */
  provider?: string | null;
  /** Optional model override; meaningful together with `provider`. */
  model?: string | null;
  /** Bot ids of the room's members (excluding the user), for avatar stacks. */
  member_bot_ids?: string[];
  /** Members are temporary; completing the room removes their profiles. */
  ephemeral_members?: boolean;
}

export interface CrewRoomMember {
  room_id: string;
  bot_id: string;
  name?: string | null;
  role: string;
  status: string;
  joined_at_ms: number;
}

export interface CrewRoomTask {
  id: string;
  room_id: string;
  parent_id?: string | null;
  title: string;
  prompt: string;
  status: string;
  assigned_bot_id?: string | null;
  depends_on: string[];
  priority?: number | string | null;
  session_id?: string | null;
  thread_id?: string | null;
  result?: string | null;
  evidence?: string | null;
  error?: string | null;
  created_at_ms: number;
  updated_at_ms: number;
  started_at_ms?: number | null;
  ended_at_ms?: number | null;
}

export interface CrewRoomEvent {
  id: string;
  room_id: string;
  task_id?: string | null;
  bot_id?: string | null;
  kind: string;
  message: string;
  detail_json?: string | null;
  created_at_ms: number;
}

export interface CrewRoomVerification {
  id: string;
  room_id: string;
  task_id?: string | null;
  kind: string;
  status: string;
  summary: string;
  evidence?: string | null;
  created_at_ms: number;
}

export interface CrewRoomChange {
  id: string;
  room_id: string;
  task_id?: string | null;
  file_path: string;
  action: string;
  additions: number;
  deletions: number;
  conflict: boolean;
  created_at_ms: number;
}

export interface CrewRoomDetail {
  room: CrewRoom;
  members: CrewRoomMember[];
  tasks: CrewRoomTask[];
  events: CrewRoomEvent[];
  verifications: CrewRoomVerification[];
  changes: CrewRoomChange[];
  artifacts: ArtifactDetail[];
}

export interface CrewRoomCreateInput {
  name: string;
  objective: string;
  kind?: string;
  workspace_dir: string;
  lead_bot_id?: string | null;
  member_bot_ids?: string[];
  create_worktree?: boolean;
  base_branch?: string | null;
  auto_plan?: boolean;
  auto_start?: boolean;
}

export interface CrewRoomListFilter {
  workspaceDir?: string;
  status?: string;
  query?: string;
  limit?: number;
}

export interface CrewRoomPatch {
  name?: string;
  objective?: string;
  kind?: string;
  status?: string;
  progress?: number;
  latest_update?: string;
  branch?: string;
  worktree_dir?: string;
  lead_bot_id?: string | null;
  auto_plan?: boolean;
  auto_start?: boolean;
}

export interface CrewRoomTaskCreateInput {
  title: string;
  prompt: string;
  assigned_bot_id?: string | null;
  depends_on?: string[];
  priority?: number | string | null;
}

export interface CrewRoomTaskPatch {
  title?: string;
  prompt?: string;
  status?: string;
  assigned_bot_id?: string | null;
  depends_on?: string[];
  priority?: number | string | null;
  result?: string;
  evidence?: string;
  error?: string;
}

export interface CrewRoomVerifyInput {
  kind: string;
  status: string;
  summary: string;
  evidence?: string | null;
  taskId?: string | null;
}

export function roomCreate(input: CrewRoomCreateInput): Promise<CrewRoomDetail> {
  return invoke<CrewRoomDetail>('room_create', { input });
}

export function roomList(filter: CrewRoomListFilter = {}): Promise<CrewRoom[]> {
  return invoke<CrewRoom[]>('room_list', {
    workspaceDir: filter.workspaceDir,
    status: filter.status,
    query: filter.query,
    limit: filter.limit,
  });
}

export function roomGet(roomId: string): Promise<CrewRoomDetail> {
  return invoke<CrewRoomDetail>('room_get', { roomId });
}

export function roomUpdate(roomId: string, patch: CrewRoomPatch): Promise<CrewRoom> {
  return invoke<CrewRoom>('room_update', { roomId, patch });
}

export interface CrewRoomSettings {
  provider?: string | null;
  model?: string | null;
}

/**
 * Set (or clear, with nulls) the room's provider/model override. The backend
 * falls back to the app default for any field left null.
 */
export function roomSettingsUpdate(roomId: string, settings: CrewRoomSettings = {}): Promise<CrewRoom> {
  return invoke<CrewRoom>('room_settings_update', {
    roomId,
    provider: settings.provider ?? null,
    model: settings.model ?? null,
  });
}

export function roomMemberUpdate(roomId: string, botId: string, role: string | null): Promise<CrewRoomMember> {
  return invoke<CrewRoomMember>('room_member_update', { roomId, botId, role });
}

export function roomAddMember(roomId: string, botId: string, role?: string | null): Promise<CrewRoomMember> {
  return invoke<CrewRoomMember>('room_add_member', { roomId, botId, role: role ?? null });
}

export function roomRemoveMember(roomId: string, botId: string): Promise<boolean> {
  return invoke<boolean>('room_remove_member', { roomId, botId });
}

export function roomSendMessage(roomId: string, content: string, fromBotId?: string | null): Promise<CrewRoomEvent> {
  return invoke<CrewRoomEvent>('room_send_message', {
    roomId,
    content,
    fromBotId: fromBotId ?? null,
  });
}

export function roomDelegate(roomId: string): Promise<CrewRoomDetail> {
  return invoke<CrewRoomDetail>('room_delegate', { roomId });
}

export function roomTaskCreate(roomId: string, input: CrewRoomTaskCreateInput): Promise<CrewRoomTask> {
  return invoke<CrewRoomTask>('room_task_create', { roomId, input });
}

export function roomTaskUpdate(roomId: string, taskId: string, patch: CrewRoomTaskPatch): Promise<CrewRoomTask> {
  return invoke<CrewRoomTask>('room_task_update', { roomId, taskId, patch });
}

export function roomVerify(roomId: string, input: CrewRoomVerifyInput): Promise<CrewRoomDetail> {
  return invoke<CrewRoomDetail>('room_verify', {
    roomId,
    kind: input.kind,
    status: input.status,
    summary: input.summary,
    evidence: input.evidence ?? null,
    taskId: input.taskId ?? null,
  });
}

export function roomComplete(roomId: string, force?: boolean): Promise<CrewRoom> {
  return invoke<CrewRoom>('room_complete', { roomId, force: force ?? false });
}

export function roomCancel(roomId: string): Promise<CrewRoom> {
  return invoke<CrewRoom>('room_cancel', { roomId });
}

export function roomChangesRefresh(roomId: string): Promise<CrewRoomChange[]> {
  return invoke<CrewRoomChange[]>('room_changes_refresh', { roomId });
}

export function roomEvents(roomId: string, limit?: number): Promise<CrewRoomEvent[]> {
  return invoke<CrewRoomEvent[]>('room_events', { roomId, limit });
}

export function roomTasks(roomId: string): Promise<CrewRoomTask[]> {
  return invoke<CrewRoomTask[]>('room_tasks', { roomId });
}

export function roomArtifacts(roomId: string): Promise<ArtifactDetail[]> {
  return invoke<ArtifactDetail[]>('room_artifacts', { roomId });
}
