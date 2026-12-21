import { describe, expect, it } from 'vitest';
import {
  crewAgentKey,
  findRemoteAgentForLocalProfile,
  isLocalAgent,
  localProfileToRemoteDraft,
  localProfileToRemotePatch,
  mapLocalBotToAgent,
  mapLocalTaskToCrewTask,
} from '../local';
import type { CrewAgent, LocalBotProfile, LocalBotTask } from '../types';

const profile: LocalBotProfile = {
  id: 'bot-1',
  name: 'Inbox triage',
  persona: 'You sort the inbox and never send without approval.',
  kind: 'general',
  provider: 'anthropic',
  model: 'claude-sonnet-4-5',
  dir: 'C:\\projects\\inbox',
  thread_id: 'thread-1',
  max_turns: 12,
  enabled: true,
  avatar: 'cetus',
  memory_enabled: true,
  memory_notes: 'private note with a secret token-abc',
  permission_level: 'ask',
  allowed_tools: ['view_file', 'run_command'],
  denied_tools: ['delete_file'],
  created_at_ms: 1_700_000_000_000,
  updated_at_ms: 1_700_000_100_000,
  last_run_at_ms: 1_700_000_200_000,
};

const task: LocalBotTask = {
  id: 'task-1',
  bot_id: 'bot-1',
  thread_id: 'thread-1',
  session_id: 'session-1',
  prompt: 'Triage the new mail',
  status: 'running',
  error: null,
  created_at_ms: 1_700_000_300_000,
  started_at_ms: 1_700_000_301_000,
  ended_at_ms: null,
  prompt_tokens: 120,
  completion_tokens: 45,
  cost_usd: 0.0123,
  retry_of: null,
};

describe('local Crew profile mapping', () => {
  it('maps a BotProfile onto CrewAgent and marks it local', () => {
    const agent = mapLocalBotToAgent(profile);
    expect(agent).toMatchObject({
      id: 'bot-1',
      name: 'Inbox triage',
      description: profile.persona,
      system_prompt: profile.persona,
      provider: 'anthropic',
      model: 'claude-sonnet-4-5',
      cwd: 'C:\\projects\\inbox',
      status: 'enabled',
      source: 'local',
      kind: 'general',
      enabled: true,
      max_turns: 12,
      thread_id: 'thread-1',
      last_run_at_ms: 1_700_000_200_000,
      created_at_ms: 1_700_000_000_000,
      updated_at_ms: 1_700_000_100_000,
    });
    expect(agent.local_profile).toBe(profile);
    expect(isLocalAgent(agent)).toBe(true);
    expect(isLocalAgent({ source: 'remote' })).toBe(false);
    expect(isLocalAgent(null)).toBe(false);
  });

  it('maps null provider/model to empty strings and disabled profiles honestly', () => {
    const agent = mapLocalBotToAgent({
      ...profile,
      provider: null,
      model: null,
      enabled: false,
    });
    expect(agent.provider).toBe('');
    expect(agent.model).toBe('');
    expect(agent.status).toBe('disabled');
    expect(agent.enabled).toBe(false);
  });

  it('keys local and remote agents in separate namespaces', () => {
    expect(crewAgentKey({ id: 'same', source: 'local' })).toBe('local:same');
    expect(crewAgentKey({ id: 'same', source: 'remote' })).toBe('remote:same');
    expect(crewAgentKey({ id: 'same' })).toBe('remote:same');
  });

});

describe('local Crew task mapping', () => {
  it('maps a BotTask onto CrewTask with sensible defaults and extended fields', () => {
    const mapped = mapLocalTaskToCrewTask(task, 'C:\\projects\\inbox');
    expect(mapped).toMatchObject({
      id: 'task-1',
      kind: 'task',
      status: 'running',
      goal: 'Triage the new mail',
      dir: 'C:\\projects\\inbox',
      created_at_ms: 1_700_000_300_000,
      error: null,
      turns: 0,
      tool_calls: 0,
      files_changed: 0,
      insertions: 0,
      deletions: 0,
      untracked_files: 0,
      source: 'local',
      bot_id: 'bot-1',
      thread_id: 'thread-1',
      session_id: 'session-1',
      prompt_tokens: 120,
      completion_tokens: 45,
      cost_usd: 0.0123,
      retry_of: null,
    });
    expect(mapped.artifact).toBeNull();
    expect(mapped.summary).toBeNull();
  });

  it('keeps the task error and retry link', () => {
    const mapped = mapLocalTaskToCrewTask({
      ...task,
      status: 'failed',
      error: 'Provider unavailable',
      retry_of: 'task-0',
    });
    expect(mapped.status).toBe('failed');
    expect(mapped.error).toBe('Provider unavailable');
    expect(mapped.retry_of).toBe('task-0');
    expect(mapped.dir).toBe('');
  });
});

describe('local profile to server sync payload', () => {
  it('maps persona -> system_prompt, dir -> cwd, provider/model and never sends secrets', () => {
    const draft = localProfileToRemoteDraft(profile);
    expect(draft).toEqual({
      name: 'Inbox triage',
      system_prompt: profile.persona,
      cwd: 'C:\\projects\\inbox',
      provider: 'anthropic',
      model: 'claude-sonnet-4-5',
    });
    expect(Object.keys(draft).sort()).toEqual([
      'cwd',
      'model',
      'name',
      'provider',
      'system_prompt',
    ]);
    expect(JSON.stringify(draft)).not.toContain('secret');
    expect(JSON.stringify(draft)).not.toContain('thread-1');
    expect(localProfileToRemotePatch(profile).status).toBe('active');
    expect(
      localProfileToRemotePatch({ ...profile, enabled: false }).status,
    ).toBe('disabled');
  });

  it('matches an existing remote agent by id first, then case-insensitive name', () => {
    const byId: CrewAgent = {
      id: 'bot-1',
      name: 'Renamed elsewhere',
      description: '',
      provider: '',
      model: '',
      system_prompt: '',
      cwd: '',
      created_at_ms: 0,
      updated_at_ms: 0,
      status: 'active',
    };
    const byName: CrewAgent = { ...byId, id: 'remote-9', name: '  inbox TRIAGE ' };
    expect(findRemoteAgentForLocalProfile(profile, [byName, byId])).toBe(byId);
    expect(findRemoteAgentForLocalProfile(profile, [byName])).toBe(byName);
    expect(findRemoteAgentForLocalProfile(profile, [])).toBeNull();
  });
});
