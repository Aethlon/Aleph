import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import AgentPanel, { BotsPanel } from '../AgentPanel';
import { useStore } from '../../../store';
import { useAgentWindowStore } from '../../../agent-window/agentStore';
import type { BotProfile, BotTask } from '../../../lib/api/bots';

const {
  listMock, createMock, updateMock, deleteMock, runMock,
  tasksMock, cancelTaskMock, retryTaskMock,
  providerListMock, modelsMock, invokeMock,
} = vi.hoisted(() => ({
  listMock: vi.fn(),
  createMock: vi.fn(),
  updateMock: vi.fn(),
  deleteMock: vi.fn(),
  runMock: vi.fn(),
  tasksMock: vi.fn(),
  cancelTaskMock: vi.fn(),
  retryTaskMock: vi.fn(),
  providerListMock: vi.fn(),
  modelsMock: vi.fn(),
  invokeMock: vi.fn(),
}));

vi.mock('../../../lib/api/bots', () => ({
  botList: () => listMock(),
  botCreate: (input: unknown) => createMock(input),
  botUpdate: (id: string, patch: unknown) => updateMock(id, patch),
  botDelete: (id: string) => deleteMock(id),
  botRun: (id: string, task: string) => runMock(id, task),
  botTasks: (botId?: string) => tasksMock(botId),
  botCancelTask: (taskId: string) => cancelTaskMock(taskId),
  botRetryTask: (taskId: string) => retryTaskMock(taskId),
  crewAuditList: () => Promise.resolve([]),
  crewDiagnostics: () => Promise.resolve({ ok: true, summary: '', issues: [] }),
  crewMemoryList: () => Promise.resolve([]),
  crewMemoryRemember: () => Promise.resolve(null),
  crewMemoryForget: () => Promise.resolve(true),
  crewMemoryRecall: () => Promise.resolve([]),
  crewMemoryJournal: () => Promise.resolve([]),
  crewMemoryUndo: () => Promise.resolve(true),
}));

vi.mock('../../../lib/transport', async (importOriginal) => ({
  ...await importOriginal<typeof import('../../../lib/transport')>(),
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));

vi.mock('../../../lib/api/providers', async (importOriginal) => ({
  ...await importOriginal<typeof import('../../../lib/api/providers')>(),
  providerList: () => providerListMock(),
  providerListModels: (provider: string) => modelsMock(provider),
}));

vi.mock('../../../lib/windowAgent', () => ({
  openAgentWindow: vi.fn(() => Promise.resolve(true)),
}));

function bot(overrides: Partial<BotProfile> = {}): BotProfile {
  return {
    id: 'bot-1',
    name: 'Reviewer',
    persona: 'Reviews diffs',
    kind: 'verify',
    provider: 'opencode-go',
    model: 'subq-savant-1.4-free',
    dir: 'C:/work/haru',
    thread_id: null,
    max_turns: null,
    enabled: true,
    created_at_ms: 1,
    updated_at_ms: 1,
    last_run_at_ms: null,
    avatar: 'nova-idle',
    memory_enabled: false,
    memory_notes: '',
    permission_level: 'ask',
    allowed_tools: [],
    denied_tools: [],
    ...overrides,
  };
}

function task(overrides: Partial<BotTask> = {}): BotTask {
  return {
    id: 'task-1',
    bot_id: 'bot-1',
    thread_id: 'thread-1',
    session_id: 'session-1',
    prompt: 'Check the diff',
    status: 'completed',
    error: null,
    created_at_ms: Date.now() - 30_000,
    started_at_ms: Date.now() - 29_000,
    ended_at_ms: Date.now() - 28_000,
    prompt_tokens: 100,
    completion_tokens: 20,
    cost_usd: 0.0012,
    retry_of: null,
    ...overrides,
  };
}

function openBots() {
  render(<AgentPanel onClose={vi.fn()} />);
  fireEvent.click(within(screen.getByRole('group', { name: 'Crew views' })).getByRole('button', { name: /Crew/ }));
}

beforeEach(() => {
  vi.clearAllMocks();
  listMock.mockResolvedValue([]);
  createMock.mockResolvedValue(undefined);
  updateMock.mockResolvedValue(undefined);
  tasksMock.mockResolvedValue([]);
  cancelTaskMock.mockResolvedValue(true);
  retryTaskMock.mockResolvedValue({ bot_id: 'bot-1', session_id: 'session-1', thread_id: 'thread-1' });
  invokeMock.mockImplementation(async (cmd: string) => {
    if (cmd === 'scheduled_tasks_list') return [];
    if (cmd === 'scheduled_tasks_toggle' || cmd === 'scheduled_tasks_run_now') return {};
    if (cmd === 'scheduled_tasks_delete') return true;
    if (cmd === 'scheduled_tasks_create_automation') return {};
    return null;
  });
  useStore.setState(({ profile }) => ({
    profile: { ...profile, aiEditApiProvider: 'openai', aiModel: 'current-model' },
  }));
  providerListMock.mockResolvedValue([{ provider: 'openai', has_key: true, model: 'other' }]);
  modelsMock.mockResolvedValue({ models: [], source: 'live' });
});

describe('AgentPanel bots section', () => {
  it('renders bot rows with the provider/model line or session default', async () => {
    listMock.mockResolvedValue([
      bot(),
      bot({
        id: 'bot-2',
        name: 'Scout',
        kind: 'research',
        provider: null,
        model: null,
        enabled: false,
        last_run_at_ms: Date.now() - 5 * 60_000,
      }),
    ]);

    openBots();

    expect(await screen.findByText('opencode-go · subq-savant-1.4-free')).toBeInTheDocument();
    expect(screen.getByText('session default')).toBeInTheDocument();
    expect(screen.getByText(/last run/)).toBeInTheDocument();
    expect(screen.getByText('never run')).toBeInTheDocument();
    expect(screen.getByText('disabled')).toBeInTheDocument();
  });

  it('pins the composer selection rather than a mutable provider default', async () => {
    openBots();
    fireEvent.click(await screen.findByRole('button', { name: 'New crew member' }));

    fireEvent.change(screen.getByLabelText('Crew member name'), { target: { value: 'Writer' } });
    fireEvent.change(screen.getByLabelText('Crew member instructions'), { target: { value: 'Writes docs' } });
    fireEvent.change(screen.getByLabelText('Crew member role'), { target: { value: 'edit' } });
    fireEvent.change(screen.getByLabelText('Crew member directory'), { target: { value: 'C:/work/haru' } });
    await screen.findByText(/openai · current-model/);
    expect(modelsMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Create crew member' }));

    await waitFor(() =>
      expect(createMock).toHaveBeenCalledWith({
        name: 'Writer',
        persona: 'Writes docs',
        kind: 'edit',
        provider: 'openai',
        model: 'current-model',
        dir: 'C:/work/haru',
        max_turns: null,
        avatar: 'crew-purple-mage',
        memory_enabled: false,
        memory_notes: '',
        permission_level: 'ask',
        allowed_tools: [],
        denied_tools: [],
      }),
    );
  });

  it('saves the selected avatar, memory settings, permissions and tool lists', async () => {
    openBots();
    fireEvent.click(await screen.findByRole('button', { name: 'New crew member' }));

    fireEvent.change(screen.getByLabelText('Crew member name'), { target: { value: 'Writer' } });
    fireEvent.change(screen.getByLabelText('Crew member directory'), { target: { value: 'C:/work/haru' } });
    const avatars = screen.getByRole('group', { name: 'Choose an avatar' });
    fireEvent.click(within(avatars).getByRole('button', { name: 'Coder' }));
    expect(within(avatars).getByRole('button', { name: 'Coder' })).toHaveAttribute('aria-pressed', 'true');
    fireEvent.click(screen.getByLabelText('Crew member memory enabled'));
    fireEvent.change(screen.getByLabelText('Crew member memory notes'), { target: { value: 'Keep answers terse' } });
    fireEvent.change(screen.getByLabelText('Crew member permission level'), { target: { value: 'edits' } });
    fireEvent.change(screen.getByLabelText('Crew member allowed tools'), {
      target: { value: 'read_file, write_file\nrun_command' },
    });
    fireEvent.change(screen.getByLabelText('Crew member denied tools'), {
      target: { value: 'delete_file\n run_command' },
    });
    await screen.findByText(/openai · current-model/);
    fireEvent.click(screen.getByRole('button', { name: 'Create crew member' }));

    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      avatar: 'crew-purple-coder',
      memory_enabled: true,
      memory_notes: 'Keep answers terse',
      permission_level: 'edits',
      allowed_tools: ['read_file', 'write_file', 'run_command'],
      denied_tools: ['delete_file', 'run_command'],
    })));
  });

  it('discovers linked models independently and excludes unusable choices', async () => {
    providerListMock.mockResolvedValue([
      { provider: 'offline', has_key: false },
      { provider: 'blocked', has_key: true, availability_reason: 'plan_upgrade_required' },
      { provider: 'other', has_key: true },
    ]);
    modelsMock.mockResolvedValue({ source: 'live', models: [
      { id: 'retired', deprecated: true },
      { id: 'unsupported', routes: [{ api: 'unknown', supported: false }] },
      { id: 'chosen' },
    ] });
    render(<BotsPanel initialCreate projectPath="/project" onNotice={vi.fn()} />);
    await screen.findByText(/Current setup unavailable/);
    fireEvent.change(screen.getByLabelText('Crew member name'), { target: { value: 'Writer' } });
    expect(screen.getByRole('button', { name: 'Create crew member' })).toBeDisabled();
    fireEvent.change(screen.getByLabelText('Crew member provider setup'), { target: { value: 'linked' } });
    expect(screen.queryByText('offline')).toBeNull();
    expect(screen.getByText(/blocked — unavailable/)).toBeDisabled();
    fireEvent.change(screen.getByLabelText('Crew member provider'), { target: { value: 'other' } });
    await screen.findByText('chosen');
    expect(modelsMock).toHaveBeenCalledWith('other');
    expect(screen.queryByText(/retired|unsupported/)).toBeNull();
    fireEvent.change(screen.getByLabelText('Crew member model'), { target: { value: 'chosen' } });
    fireEvent.click(screen.getByRole('button', { name: 'Create crew member' }));
    await waitFor(() => expect(createMock).toHaveBeenCalledWith(expect.objectContaining({
      provider: 'other', model: 'chosen',
    })));
    expect(useStore.getState().profile).toMatchObject({ aiEditApiProvider: 'openai', aiModel: 'current-model' });
  });

  it('opens provider setup in ADE when no accounts are linked', async () => {
    providerListMock.mockResolvedValue([]);
    const close = vi.fn();
    render(<BotsPanel initialCreate projectPath="/project" onNotice={vi.fn()} onOpenProviderSettings={close} />);
    await screen.findByText(/Connect a provider/);
    fireEvent.click(screen.getByRole('button', { name: 'Provider settings' }));
    expect(close).toHaveBeenCalled();
    expect(useAgentWindowStore.getState().settingsOpen).toBe(true);
    useAgentWindowStore.getState().setSettingsOpen(false);
  });

  it('runs a bot with the task and reports the thread', async () => {
    listMock.mockResolvedValue([bot({ thread_id: 'thread-9' })]);
    runMock.mockResolvedValue({ bot_id: 'bot-1', session_id: 'session-1', thread_id: 'thread-9' });

    openBots();
    fireEvent.click(await screen.findByRole('button', { name: 'Run Reviewer' }));
    fireEvent.change(screen.getByLabelText('Task for Reviewer'), {
      target: { value: 'check the diff' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Start this crew run' }));

    await waitFor(() => expect(runMock).toHaveBeenCalledWith('bot-1', 'check the diff'));
    expect(await screen.findByText(/Crew member 'Reviewer' running/)).toBeInTheDocument();
  });

  it('edits an existing crew profile with all fields prefilled and saves a patch', async () => {
    providerListMock.mockResolvedValue([{ provider: 'opencode-go', has_key: true }]);
    modelsMock.mockResolvedValue({ models: [{ id: 'subq-savant-1.4-free' }], source: 'live' });
    listMock.mockResolvedValue([bot({
      avatar: 'crew-purple-coder',
      memory_enabled: true,
      memory_notes: 'Remember style',
      permission_level: 'edits',
      allowed_tools: ['read_file', 'write_file'],
      denied_tools: ['run_command'],
      max_turns: 5,
    })]);

    openBots();
    fireEvent.click(await screen.findByRole('button', { name: 'Edit Reviewer' }));

    expect(screen.getByLabelText('Crew member name')).toHaveValue('Reviewer');
    expect(screen.getByLabelText('Crew member instructions')).toHaveValue('Reviews diffs');
    expect(screen.getByLabelText('Crew member role')).toHaveValue('verify');
    expect(screen.getByLabelText('Crew member directory')).toHaveValue('C:/work/haru');
    expect(screen.getByLabelText('Crew member max turns')).toHaveValue(5);
    expect(screen.getByLabelText('Crew member memory enabled')).toBeChecked();
    expect(screen.getByLabelText('Crew member memory notes')).toHaveValue('Remember style');
    expect(screen.getByLabelText('Crew member permission level')).toHaveValue('edits');
    expect(screen.getByLabelText('Crew member allowed tools')).toHaveValue('read_file, write_file');
    expect(screen.getByLabelText('Crew member denied tools')).toHaveValue('run_command');
    const avatars = screen.getByRole('group', { name: 'Choose an avatar' });
    expect(within(avatars).getByRole('button', { name: 'Coder' })).toHaveAttribute('aria-pressed', 'true');

    fireEvent.change(screen.getByLabelText('Crew member name'), { target: { value: 'Senior Reviewer' } });
    fireEvent.change(screen.getByLabelText('Crew member role'), { target: { value: 'pr' } });
    fireEvent.click(within(avatars).getByRole('button', { name: 'Artist' }));
    fireEvent.change(screen.getByLabelText('Crew member permission level'), { target: { value: 'full' } });
    fireEvent.change(screen.getByLabelText('Crew member memory notes'), { target: { value: 'Updated notes' } });
    fireEvent.change(screen.getByLabelText('Crew member allowed tools'), { target: { value: 'read_file\nwrite_file' } });
    fireEvent.change(screen.getByLabelText('Crew member denied tools'), { target: { value: '' } });
    fireEvent.change(screen.getByLabelText('Crew member max turns'), { target: { value: '9' } });

    const save = screen.getByRole('button', { name: 'Save changes' });
    await waitFor(() => expect(save).toBeEnabled());
    fireEvent.click(save);

    await waitFor(() => expect(updateMock).toHaveBeenCalledWith('bot-1', {
      name: 'Senior Reviewer',
      persona: 'Reviews diffs',
      kind: 'pr',
      provider: 'opencode-go',
      model: 'subq-savant-1.4-free',
      dir: 'C:/work/haru',
      max_turns: 9,
      avatar: 'crew-purple-artist',
      memory_enabled: true,
      memory_notes: 'Updated notes',
      permission_level: 'full',
      allowed_tools: ['read_file', 'write_file'],
      denied_tools: [],
    }));
    expect(createMock).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByLabelText('Crew member name')).toBeNull());
  });

  it('cancels editing without saving and opens a fresh create form', async () => {
    listMock.mockResolvedValue([bot()]);
    openBots();
    fireEvent.click(await screen.findByRole('button', { name: 'Edit Reviewer' }));
    fireEvent.change(screen.getByLabelText('Crew member name'), { target: { value: 'Changed' } });
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));

    expect(screen.queryByLabelText('Crew member name')).toBeNull();
    expect(updateMock).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'New crew member' }));
    expect(screen.getByLabelText('Crew member name')).toHaveValue('');
    expect(screen.getByLabelText('Crew member memory enabled')).not.toBeChecked();
    expect(screen.getByRole('button', { name: 'Create crew member' })).toBeInTheDocument();
  });

  it('renders the persisted avatar and saves popover avatar changes through the backend', async () => {
    listMock.mockResolvedValue([bot({ avatar: 'crew-purple-mage' })]);
    openBots();
    const trigger = await screen.findByRole('button', { name: 'Change avatar for Reviewer' });
    expect(trigger.querySelector('img')).toHaveAttribute('src', '/bots/crew-purple-mage.webp');

    fireEvent.click(trigger);
    fireEvent.click(await screen.findByRole('button', { name: 'Coder' }));
    await waitFor(() => expect(updateMock).toHaveBeenCalledWith('bot-1', { avatar: 'crew-purple-coder' }));
  });

  it('shows task status, usage and errors, and supports cancel and retry', async () => {
    const running = task({
      id: 'task-run',
      status: 'running',
      prompt: 'Check PR',
      prompt_tokens: 100,
      completion_tokens: 20,
      cost_usd: 0.0012,
      created_at_ms: Date.now() - 10_000,
    });
    const failed = task({
      id: 'task-fail',
      status: 'failed',
      prompt: 'Fix bug',
      error: 'boom',
      prompt_tokens: 50,
      completion_tokens: 0,
      cost_usd: 0.0008,
    });
    listMock.mockResolvedValue([bot()]);
    tasksMock
      .mockResolvedValueOnce([running, failed])
      .mockResolvedValue([{ ...running, status: 'cancelled', ended_at_ms: Date.now() }, failed]);

    openBots();
    await waitFor(() => expect(tasksMock).toHaveBeenCalledWith('bot-1'));
    fireEvent.click(await screen.findByRole('button', { name: 'Activity for Reviewer' }));

    expect(await screen.findByText('Check PR')).toBeInTheDocument();
    expect(screen.getByText('running')).toBeInTheDocument();
    expect(screen.getByText('failed')).toBeInTheDocument();
    expect(screen.getByText('boom')).toBeInTheDocument();
    expect(screen.getByText('170 tokens')).toBeInTheDocument();
    expect(screen.getByText('$0.0020')).toBeInTheDocument();
    expect(screen.getByText('120 tokens')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Cancel task task-run' }));
    await waitFor(() => expect(cancelTaskMock).toHaveBeenCalledWith('task-run'));
    await screen.findByRole('button', { name: 'Retry task task-run' });

    fireEvent.click(screen.getByRole('button', { name: 'Retry task task-fail' }));
    await waitFor(() => expect(retryTaskMock).toHaveBeenCalledWith('task-fail'));
    expect(await screen.findByText(/Retrying task in thread thread-1/)).toBeInTheDocument();
    expect(tasksMock.mock.calls.length).toBeGreaterThanOrEqual(3);
  });

  it('manages per-crew routines with create, toggle, run now and delete', async () => {
    const baseRoutine = {
      dir: 'C:/work/haru',
      trigger: 'interval' as const,
      interval_minutes: 30,
      enabled: true,
      worktree: false,
      created_at_ms: 1,
      updated_at_ms: 1,
      run_count: 0,
    };
    let routineList = [
      { ...baseRoutine, id: 'r1', name: 'Nightly', prompt: 'Review nightly', bot_id: 'bot-1' },
      { ...baseRoutine, id: 'r2', name: 'Other crew', prompt: 'Not mine', bot_id: 'bot-2' },
    ];
    invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'scheduled_tasks_list') return routineList;
      if (cmd === 'scheduled_tasks_create_automation') {
        const input = (args as { input: { name: string; prompt: string; interval_minutes: number; bot_id: string } }).input;
        const created = {
          ...baseRoutine,
          id: 'r3',
          name: input.name,
          prompt: input.prompt,
          interval_minutes: input.interval_minutes,
          bot_id: input.bot_id,
        };
        routineList = [...routineList, created];
        return created;
      }
      if (cmd === 'scheduled_tasks_toggle') {
        const { id, enabled } = args as { id: string; enabled: boolean };
        routineList = routineList.map((routine) => (routine.id === id ? { ...routine, enabled } : routine));
        return routineList.find((routine) => routine.id === id) ?? null;
      }
      if (cmd === 'scheduled_tasks_run_now') {
        const { id } = args as { id: string };
        return routineList.find((routine) => routine.id === id) ?? null;
      }
      if (cmd === 'scheduled_tasks_delete') {
        const { id } = args as { id: string };
        routineList = routineList.filter((routine) => routine.id !== id);
        return true;
      }
      return null;
    });
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(true);
    listMock.mockResolvedValue([bot()]);

    try {
      openBots();
      fireEvent.click(await screen.findByRole('button', { name: 'Routines for Reviewer' }));

      expect(await screen.findByText('Nightly')).toBeInTheDocument();
      expect(screen.queryByText('Other crew')).toBeNull();

      fireEvent.change(screen.getByLabelText('Routine name for Reviewer'), { target: { value: 'Weekly' } });
      fireEvent.change(screen.getByLabelText('Routine prompt for Reviewer'), { target: { value: 'Summarize' } });
      fireEvent.change(screen.getByLabelText('Routine interval minutes for Reviewer'), { target: { value: '60' } });
      const add = screen.getByRole('button', { name: 'Add routine for Reviewer' });
      expect(add).toBeEnabled();
      fireEvent.click(add);

      await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('scheduled_tasks_create_automation', {
        input: {
          dir: 'C:/work/haru',
          name: 'Weekly',
          prompt: 'Summarize',
          trigger_kind: 'interval',
          interval_minutes: 60,
          bot_id: 'bot-1',
        },
      }));
      expect(await screen.findByText('Weekly')).toBeInTheDocument();

      fireEvent.click(screen.getByRole('button', { name: 'Pause routine Nightly' }));
      await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('scheduled_tasks_toggle', {
        id: 'r1',
        enabled: false,
      }));

      fireEvent.click(screen.getByRole('button', { name: 'Run routine Nightly now' }));
      await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('scheduled_tasks_run_now', { id: 'r1' }));

      fireEvent.click(screen.getByRole('button', { name: 'Delete routine Nightly' }));
      await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('scheduled_tasks_delete', { id: 'r1' }));
      await waitFor(() => expect(screen.queryByText('Nightly')).toBeNull());
    } finally {
      confirm.mockRestore();
    }
  });
});
