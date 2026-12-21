import { act, render, renderHook, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invoke = vi.fn();

vi.mock('../../../lib/transport', () => ({
  invoke: (...args: unknown[]) => invoke(...args),
  listen: vi.fn().mockResolvedValue(() => {}),
}));

import * as client from '../client';
import { CrewView } from '../CrewView';
import { LocalSyncControl } from '../components/LocalSyncControl';
import { CREW_ONBOARDING_STORAGE_KEY } from '../onboarding';
import { LOCAL_TASK_POLL_MS, useLocalCrewTasks } from '../useCrew';
import type { LocalBotProfile, LocalBotTask } from '../types';

const profile: LocalBotProfile = {
  id: 'bot-1',
  name: 'Inbox triage',
  persona: 'Sorts the inbox and never sends without approval.',
  kind: 'general',
  provider: 'anthropic',
  model: 'claude-sonnet-4-5',
  dir: 'C:\\projects\\inbox',
  thread_id: 'thread-1',
  max_turns: 12,
  enabled: true,
  avatar: 'cetus',
  memory_enabled: true,
  memory_notes: 'private note with secret-token-abc',
  permission_level: 'ask',
  allowed_tools: ['view_file'],
  denied_tools: ['delete_file'],
  created_at_ms: 1_700_000_000_000,
  updated_at_ms: 1_700_000_100_000,
  last_run_at_ms: null,
};

const runningTask: LocalBotTask = {
  id: 'task-1',
  bot_id: 'bot-1',
  thread_id: 'thread-1',
  session_id: 'session-1',
  prompt: 'Fix the bug',
  status: 'running',
  error: null,
  created_at_ms: 1_700_000_300_000,
  started_at_ms: 1_700_000_301_000,
  ended_at_ms: null,
  prompt_tokens: null,
  completion_tokens: null,
  cost_usd: null,
  retry_of: null,
};

const remoteAgent = {
  id: 'remote-1',
  name: 'Inbox triage',
  description: '',
  provider: 'anthropic',
  model: 'claude-sonnet-4-5',
  system_prompt: '',
  cwd: 'C:\\projects\\inbox',
  created_at_ms: 1,
  updated_at_ms: 2,
  status: 'active',
};

function stubRemoteUnconfigured() {
  invoke.mockImplementation((command: string) => {
    switch (command) {
      case 'crew_get_settings':
        return Promise.resolve({ base_url: '', has_token: false, configured: false });
      case 'crew_list_agents':
      case 'crew_list_triggers':
        return Promise.reject({
          kind: 'not_configured',
          message: 'The HARU server is not configured.',
        });
      case 'bot_list':
        return Promise.resolve([profile]);
      case 'bot_tasks':
        return Promise.resolve([]);
      default:
        return Promise.resolve(undefined);
    }
  });
}

beforeEach(() => {
  invoke.mockReset();
  localStorage.setItem(
    CREW_ONBOARDING_STORAGE_KEY,
    JSON.stringify({ outcome: 'skipped', at: 1 }),
  );
});

afterEach(() => {
  vi.useRealTimers();
  localStorage.removeItem(CREW_ONBOARDING_STORAGE_KEY);
});

describe('local Crew client commands', () => {
  it('calls the exact local bot commands and arguments', async () => {
    invoke.mockResolvedValue([]);
    await client.localListBots();
    expect(invoke).toHaveBeenLastCalledWith('bot_list', undefined);

    invoke.mockResolvedValue({ bot_id: 'bot-1', session_id: 's', thread_id: 't' });
    await client.localRunBot('bot-1', 'Fix the bug');
    expect(invoke).toHaveBeenLastCalledWith('bot_run', {
      id: 'bot-1',
      task: 'Fix the bug',
    });

    invoke.mockResolvedValue([]);
    await client.localListTasks('bot-1');
    expect(invoke).toHaveBeenLastCalledWith('bot_tasks', { botId: 'bot-1' });
    await client.localListTasks();
    expect(invoke).toHaveBeenLastCalledWith('bot_tasks', {});

    invoke.mockResolvedValue(true);
    await client.localCancelTask('task-1');
    expect(invoke).toHaveBeenLastCalledWith('bot_cancel_task', { taskId: 'task-1' });

    invoke.mockResolvedValue({ bot_id: 'bot-1', session_id: 's2', thread_id: 't' });
    await client.localRetryTask('task-1');
    expect(invoke).toHaveBeenLastCalledWith('bot_retry_task', { taskId: 'task-1' });
  });

  it('normalizes local Rust string errors to the local kind', async () => {
    invoke.mockRejectedValue('A bot needs a working directory.');
    const error = await client.localListBots().catch((cause: unknown) => cause);
    expect(error).toMatchObject({
      kind: 'local',
      message: 'A bot needs a working directory.',
    });
  });
});

describe('local Crew roster in CrewView', () => {
  it('shows local profiles when no remote server is configured', async () => {
    stubRemoteUnconfigured();
    render(<CrewView />);

    await waitFor(() => expect(screen.getAllByText('Inbox triage').length).toBeGreaterThan(0));
    expect(screen.getByText('Local device')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Open Inbox triage' })).toBeInTheDocument();
    expect(screen.getAllByText('enabled').length).toBeGreaterThan(0);
    expect(screen.getAllByText(/claude-sonnet-4-5/).length).toBeGreaterThan(0);
    // Server filter is honest about the missing connection instead of crashing.
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: /Aleph server/ }));
    expect(await screen.findByText('No Aleph server connected.')).toBeInTheDocument();
  });

  it('sends a local prompt through bot_run and cancels through bot_cancel_task', async () => {
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case 'crew_get_settings':
          return Promise.resolve({ base_url: '', has_token: false, configured: false });
        case 'crew_list_agents':
        case 'crew_list_triggers':
          return Promise.reject({
            kind: 'not_configured',
            message: 'The HARU server is not configured.',
          });
        case 'bot_list':
          return Promise.resolve([profile]);
        case 'bot_tasks':
          return Promise.resolve([runningTask]);
        case 'bot_run':
          return Promise.resolve({ bot_id: 'bot-1', session_id: 's', thread_id: 'thread-1' });
        case 'bot_cancel_task':
          return Promise.resolve(true);
        default:
          return Promise.resolve(undefined);
      }
    });

    render(<CrewView />);
    const user = userEvent.setup();
    await waitFor(() =>
      expect(screen.getAllByText('enabled').length).toBeGreaterThan(0),
    );
    const prompt = await screen.findByLabelText('Prompt');
    await user.type(prompt, 'Fix the bug');
    await user.click(screen.getByRole('button', { name: /^Send$/ }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('bot_run', {
        id: 'bot-1',
        task: 'Fix the bug',
      }),
    );
    expect(await screen.findByText('Prompt sent to Inbox triage.')).toBeInTheDocument();

    const cancel = await screen.findByRole('button', { name: /Cancel run/ });
    await user.click(cancel);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('bot_cancel_task', { taskId: 'task-1' }),
    );
    expect(await screen.findByText('Cancel requested for task-1.')).toBeInTheDocument();
  });

  it('retries a failed local task through bot_retry_task', async () => {
    invoke.mockImplementation((command: string) => {
      switch (command) {
        case 'crew_get_settings':
          return Promise.resolve({ base_url: '', has_token: false, configured: false });
        case 'crew_list_agents':
        case 'crew_list_triggers':
          return Promise.reject({
            kind: 'not_configured',
            message: 'The HARU server is not configured.',
          });
        case 'bot_list':
          return Promise.resolve([profile]);
        case 'bot_tasks':
          return Promise.resolve([
            { ...runningTask, status: 'failed', error: 'Provider unavailable' },
          ]);
        case 'bot_retry_task':
          return Promise.resolve({ bot_id: 'bot-1', session_id: 's2', thread_id: 'thread-1' });
        default:
          return Promise.resolve(undefined);
      }
    });

    render(<CrewView />);
    const user = userEvent.setup();
    expect(await screen.findByText('Provider unavailable')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /Retry run/ }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('bot_retry_task', { taskId: 'task-1' }),
    );
    expect(await screen.findByText('Retry started for task-1.')).toBeInTheDocument();
  });
});

describe('local task polling', () => {
  it('polls bot_tasks while a task is live and cleans up on unmount', async () => {
    vi.useFakeTimers();
    invoke.mockImplementation((command: string) => {
      if (command === 'bot_tasks') return Promise.resolve([runningTask]);
      return Promise.resolve(undefined);
    });

    const { result, unmount } = renderHook(() => useLocalCrewTasks('bot-1', 'C:\\projects\\inbox'));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(result.current.tasks).toHaveLength(1);
    expect(invoke).toHaveBeenCalledTimes(1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOCAL_TASK_POLL_MS);
    });
    expect(invoke).toHaveBeenCalledTimes(2);

    unmount();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(LOCAL_TASK_POLL_MS * 3);
    });
    expect(invoke).toHaveBeenCalledTimes(2);
  });
});

describe('local profile sync to server', () => {
  it('shows a quiet disabled explanation when no server is configured', () => {
    const notify = vi.fn();
    render(
      <LocalSyncControl profile={profile} serverConfigured={false} notify={notify} />,
    );
    expect(screen.getByRole('button', { name: /Save to server/ })).toBeDisabled();
    expect(
      screen.getByText(/Connect an Aleph server in settings to save this local profile/),
    ).toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalled();
  });

  it('creates a server agent with only safe mapped fields', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'crew_list_agents') return Promise.resolve([]);
      if (command === 'crew_create_agent') return Promise.resolve(remoteAgent);
      return Promise.resolve(undefined);
    });
    const notify = vi.fn();
    const onSynced = vi.fn();
    render(
      <LocalSyncControl
        profile={profile}
        serverConfigured
        notify={notify}
        onSynced={onSynced}
      />,
    );
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: /Save to server/ }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('crew_create_agent', {
        draft: {
          name: 'Inbox triage',
          system_prompt: profile.persona,
          cwd: profile.dir,
          provider: 'anthropic',
          model: 'claude-sonnet-4-5',
        },
      }),
    );
    const sent = JSON.stringify(
      invoke.mock.calls.find(([command]) => command === 'crew_create_agent'),
    );
    expect(sent).not.toContain('secret-token-abc');
    expect(sent).not.toContain('thread-1');
    expect(notify).toHaveBeenCalledWith('Inbox triage was saved to the Aleph server.');
    expect(onSynced).toHaveBeenCalledTimes(1);
  });

  it('updates the matching server agent by name', async () => {
    invoke.mockImplementation((command: string) => {
      if (command === 'crew_list_agents') return Promise.resolve([remoteAgent]);
      if (command === 'crew_update_agent') return Promise.resolve(remoteAgent);
      return Promise.resolve(undefined);
    });
    const notify = vi.fn();
    render(<LocalSyncControl profile={profile} serverConfigured notify={notify} />);
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: /Save to server/ }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith('crew_update_agent', {
        id: 'remote-1',
        patch: {
          name: 'Inbox triage',
          system_prompt: profile.persona,
          cwd: profile.dir,
          provider: 'anthropic',
          model: 'claude-sonnet-4-5',
          status: 'active',
        },
      }),
    );
    expect(notify).toHaveBeenCalledWith('Inbox triage was updated on the Aleph server.');
  });

  it('reports a sync failure through the notice strip', async () => {
    invoke.mockRejectedValue({
      kind: 'unreachable',
      message: 'Could not reach the HARU server.',
    });
    const notify = vi.fn();
    render(<LocalSyncControl profile={profile} serverConfigured notify={notify} />);
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: /Save to server/ }));

    await waitFor(() =>
      expect(notify).toHaveBeenCalledWith('Could not reach the HARU server.', 'error'),
    );
  });
});
