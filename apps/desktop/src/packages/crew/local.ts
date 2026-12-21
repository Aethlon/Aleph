/**
 * Local device Crew profiles and tasks mapped onto the Crew surface shapes,
 * plus the safe local-profile -> remote-server sync payload.
 *
 * Local profiles live in the Tauri `haru_bots` store (`bot_*` commands). They
 * are deliberately marked `source: 'local'` so the UI never presents them as
 * Aleph server agents; the raw profile is carried along for sync and
 * local-only affordances.
 */

import * as api from './client';
import type {
  CrewAgent,
  CrewAgentDraft,
  CrewAgentPatch,
  CrewTask,
  LocalBotProfile,
  LocalBotTask,
} from './types';

/** Stable roster key: local and remote ids live in different namespaces. */
export function crewAgentKey(agent: Pick<CrewAgent, 'id' | 'source'>): string {
  return `${agent.source ?? 'remote'}:${agent.id}`;
}

export function isLocalAgent(agent: { source?: string } | null | undefined): boolean {
  return agent?.source === 'local';
}

/** Map a persistent local profile onto the `CrewAgent` shape the UI renders. */
export function mapLocalBotToAgent(profile: LocalBotProfile): CrewAgent {
  return {
    id: profile.id,
    name: profile.name,
    description: profile.persona,
    provider: profile.provider ?? '',
    model: profile.model ?? '',
    system_prompt: profile.persona,
    cwd: profile.dir,
    parent_id: null,
    created_at_ms: profile.created_at_ms,
    updated_at_ms: profile.updated_at_ms,
    status: profile.enabled ? 'enabled' : 'disabled',
    source: 'local',
    kind: profile.kind,
    enabled: profile.enabled,
    thread_id: profile.thread_id,
    max_turns: profile.max_turns,
    last_run_at_ms: profile.last_run_at_ms,
    avatar: profile.avatar ?? null,
    memory_enabled: profile.memory_enabled ?? null,
    memory_notes: profile.memory_notes ?? null,
    permission_level: profile.permission_level ?? null,
    allowed_tools: profile.allowed_tools ?? null,
    denied_tools: profile.denied_tools ?? null,
    local_profile: profile,
  };
}

/** Map a local `BotTask` onto the `CrewTask` shape used by run history. */
export function mapLocalTaskToCrewTask(task: LocalBotTask, dir = ''): CrewTask {
  return {
    id: task.id,
    kind: 'task',
    status: task.status,
    goal: task.prompt,
    dir,
    created_at_ms: task.created_at_ms,
    summary: null,
    error: task.error ?? null,
    artifact: null,
    turns: 0,
    tool_calls: 0,
    checkpoint: null,
    checkpoint_short: null,
    files_changed: 0,
    insertions: 0,
    deletions: 0,
    untracked_files: 0,
    source: 'local',
    bot_id: task.bot_id,
    thread_id: task.thread_id,
    session_id: task.session_id,
    started_at_ms: task.started_at_ms,
    ended_at_ms: task.ended_at_ms,
    prompt_tokens: task.prompt_tokens,
    completion_tokens: task.completion_tokens,
    cost_usd: task.cost_usd,
    retry_of: task.retry_of,
  };
}

function trimmed(value: string | null | undefined): string | undefined {
  const text = (value ?? '').trim();
  return text ? text : undefined;
}

/**
 * Only the safe, explicit profile fields are sent to the server: persona ->
 * system_prompt, dir -> cwd, provider/model. Memory notes, tool rules, avatar
 * and thread ids are never included.
 */
export function localProfileToRemoteDraft(profile: LocalBotProfile): CrewAgentDraft {
  return {
    name: profile.name.trim(),
    system_prompt: trimmed(profile.persona),
    cwd: trimmed(profile.dir),
    provider: trimmed(profile.provider),
    model: trimmed(profile.model),
  };
}

export function localProfileToRemotePatch(profile: LocalBotProfile): CrewAgentPatch {
  return {
    ...localProfileToRemoteDraft(profile),
    status: profile.enabled ? 'active' : 'disabled',
  };
}

/** Match a synced server agent by id first, then by case-insensitive name. */
export function findRemoteAgentForLocalProfile(
  profile: LocalBotProfile,
  remoteAgents: readonly CrewAgent[],
): CrewAgent | null {
  const byId = remoteAgents.find((agent) => agent.id === profile.id);
  if (byId) return byId;
  const name = profile.name.trim().toLowerCase();
  if (!name) return null;
  return (
    remoteAgents.find((agent) => agent.name.trim().toLowerCase() === name) ?? null
  );
}

export interface LocalProfileSyncResult {
  action: 'created' | 'updated';
  agent: CrewAgent;
}

/**
 * Save a local profile to the connected Aleph server: create a new server
 * agent, or update the matching one by id/name. Throws `CrewError` when the
 * server is not configured or the request fails.
 */
export async function syncLocalProfileToServer(
  profile: LocalBotProfile,
): Promise<LocalProfileSyncResult> {
  const remoteAgents = await api.crewListAgents();
  const existing = findRemoteAgentForLocalProfile(profile, remoteAgents);
  if (existing) {
    const agent = await api.crewUpdateAgent(existing.id, localProfileToRemotePatch(profile));
    return { action: 'updated', agent };
  }
  const agent = await api.crewCreateAgent(localProfileToRemoteDraft(profile));
  return { action: 'created', agent };
}
