import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const {
  botListMock,
  botRunMock,
  botTasksMock,
  botCancelTaskMock,
  botRetryTaskMock,
  botUpdateMock,
  botCreateMock,
  botDeleteMock,
  botThreadModelMock,
  botSetThreadModelMock,
  projectThreadMock,
  providerListMock,
  providerListModelsMock,
  usageLimitsMock,
  artifactListMock,
} = vi.hoisted(() => ({
  botListMock: vi.fn(),
  botRunMock: vi.fn(),
  botTasksMock: vi.fn(),
  botCancelTaskMock: vi.fn(),
  botRetryTaskMock: vi.fn(),
  botUpdateMock: vi.fn(),
  botCreateMock: vi.fn(),
  botDeleteMock: vi.fn(),
  botThreadModelMock: vi.fn(),
  botSetThreadModelMock: vi.fn(),
  projectThreadMock: vi.fn(),
  providerListMock: vi.fn(),
  providerListModelsMock: vi.fn(),
  usageLimitsMock: vi.fn(),
  artifactListMock: vi.fn(),
}));

vi.mock('../../../lib/api/bots', () => ({
  botList: botListMock,
  botRun: botRunMock,
  botTasks: botTasksMock,
  botCancelTask: botCancelTaskMock,
  botRetryTask: botRetryTaskMock,
  botUpdate: botUpdateMock,
  botCreate: botCreateMock,
  botDelete: botDeleteMock,
  botThreadModel: botThreadModelMock,
  botSetThreadModel: botSetThreadModelMock,
}));

vi.mock('../../../lib/api/harness', () => ({
  harnessProjectThread: projectThreadMock,
}));

vi.mock('../../../lib/api/artifacts', () => ({
  artifactList: artifactListMock,
}));

vi.mock('../../../packages/aleph-artifacts/ArtifactWorkspace', () => ({
  default: ({
    initialArtifactId,
    onCloseDetail,
  }: {
    initialArtifactId?: string | null;
    onCloseDetail?: () => void;
  }) => (
    <div data-testid="crew-artifact-drawer">
      Artifact {initialArtifactId}
      <button type="button" onClick={onCloseDetail}>
        Close artifact
      </button>
    </div>
  ),
}));

vi.mock('../../../lib/api/providers', async () => {
  const actual = await vi.importActual<typeof import('../../../lib/api/providers')>(
    '../../../lib/api/providers',
  );
  return {
    ...actual,
    providerList: providerListMock,
    providerListModels: providerListModelsMock,
  };
});

vi.mock('../../../lib/api/opencode', () => ({
  openCodeUsageLimits: usageLimitsMock,
}));

vi.mock('../../conversations/useConversations', () => ({
  refreshConversations: vi.fn().mockResolvedValue(undefined),
}));

import BotsWorkspace from '../BotsWorkspace';
import { useAgentWindowStore } from '../../agentStore';

const NOW = Date.now();

const bot = {
  id: 'b1',
  name: 'Triage',
  persona: 'Helps sort incoming bugs',
  kind: 'general',
  provider: 'openai',
  model: 'gpt-5',
  dir: 'C:/default',
  thread_id: 't-bot',
  max_turns: null,
  enabled: true,
  created_at_ms: 1,
  updated_at_ms: 1,
  last_run_at_ms: NOW - 500,
  avatar: 'nova-idle',
  memory_enabled: true,
  memory_notes: '',
  permission_level: 'ask',
  allowed_tools: [],
  denied_tools: [],
};

beforeEach(() => {
  localStorage.clear();
  botListMock.mockReset();
  botListMock.mockResolvedValue([bot]);
  botRunMock.mockReset();
  botRunMock.mockResolvedValue({ bot_id: 'b1', session_id: 's1', thread_id: 't-bot' });
  botTasksMock.mockReset();
  botTasksMock.mockResolvedValue([]);
  botCancelTaskMock.mockReset();
  botCancelTaskMock.mockResolvedValue(true);
  botRetryTaskMock.mockReset();
  botRetryTaskMock.mockResolvedValue({ bot_id: 'b1', session_id: 's1', thread_id: 't-bot' });
  botUpdateMock.mockReset();
  botUpdateMock.mockImplementation(async (id: string, patch: Record<string, unknown>) => ({
    ...bot,
    id,
    ...patch,
  }));
  botCreateMock.mockReset();
  botCreateMock.mockResolvedValue({ ...bot, id: 'b-copy', name: 'Triage copy', thread_id: null });
  botDeleteMock.mockReset();
  botDeleteMock.mockResolvedValue(true);
  botThreadModelMock.mockReset();
  botThreadModelMock.mockResolvedValue(null);
  botSetThreadModelMock.mockReset();
  botSetThreadModelMock.mockImplementation(async (botId: string, threadId: string, model: Record<string, unknown> | null) => ({
    bot_id: botId,
    thread_id: threadId,
    provider: model?.provider ?? null,
    model: model?.model ?? null,
    effort: model?.effort ?? null,
    variant: model?.variant ?? null,
    updated_at_ms: NOW,
  }));
  projectThreadMock.mockReset();
  projectThreadMock.mockResolvedValue([
    {
      task_seq: 1,
      session_id: 's1',
      thread_id: 't-bot',
      dir: 'C:/default',
      goal: 'Hello',
      status: 'completed',
      started_at_ms: NOW - 1000,
      ended_at_ms: NOW - 500,
      turns_used: 1,
      files_changed: [],
      messages: [
        { seq: 1, role: 'user', content: 'Hello', ts: NOW - 1000 },
        { seq: 2, role: 'assistant', content: 'Hi there, how can I help?', ts: NOW - 500 },
      ],
    },
  ]);
  providerListMock.mockReset();
  providerListMock.mockResolvedValue([
    {
      provider: 'openai',
      name: 'OpenAI',
      has_key: true,
      base_url: null,
      model: 'gpt-5',
      availability: 'available',
    },
  ]);
  providerListModelsMock.mockReset();
  providerListModelsMock.mockResolvedValue({
    source: 'live',
    models: [{ id: 'gpt-5', name: 'GPT-5', supports_thinking: false, thinking_levels: [] }],
  });
  artifactListMock.mockReset();
  artifactListMock.mockResolvedValue([]);
  usageLimitsMock.mockReset();
  usageLimitsMock.mockResolvedValue({
    available: true,
    source: 'opencode',
    windows: [
      {
        id: 'weekly',
        label: 'Weekly limit',
        percent: 56,
        limited: false,
        resets_at_ms: NOW + 5 * 24 * 60 * 60 * 1000,
      },
    ],
    error: null,
  });
  useAgentWindowStore.setState({
    view: 'bots',
    crewBotId: 'b1',
    openConversationId: null,
    navStack: [{ view: 'bots', conversationId: null }],
    navIndex: 0,
  });
});

describe('BotsWorkspace', () => {
  it('lists crew and renders their conversation like messages without focusing the composer', async () => {
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    expect(await screen.findByRole('heading', { level: 1, name: 'Triage' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Triage' })).toBeInTheDocument();
    expect(await screen.findByText('Hi there, how can I help?')).toBeInTheDocument();
    expect(screen.getByText('Hello')).toBeInTheDocument();
    expect(screen.getByText('Today')).toBeInTheDocument();
    expect(screen.getAllByText('openai · gpt-5').length).toBeGreaterThan(0);
    expect(screen.getByLabelText('Message Triage')).not.toHaveFocus();
  });

  it('shows an inline artifact opener and slides open the artifact drawer', async () => {
    artifactListMock.mockResolvedValue([
      {
        id: 'art-1',
        project_dir: 'C:/default',
        session_id: 's1',
        agent_id: null,
        title: 'Deep report',
        type: 'document',
        renderer: 'markdown',
        version: 1,
        created_at_ms: NOW - 100,
        updated_at_ms: NOW - 50,
        read_only: false,
      },
    ]);
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    const opener = await screen.findByRole('button', { name: 'Open artifact Deep report' });
    fireEvent.click(opener);
    expect(await screen.findByTestId('crew-artifact-drawer')).toHaveTextContent('art-1');
  });

  it('texts a crew member and shows the typing state while the run is in flight', async () => {
    const user = userEvent.setup();
    const runningTask = {
      id: 'task-1',
      bot_id: 'b1',
      thread_id: 't-bot',
      session_id: 's2',
      prompt: 'Ping',
      status: 'running',
      error: null,
      created_at_ms: NOW,
      started_at_ms: NOW,
      ended_at_ms: null,
      prompt_tokens: 0,
      completion_tokens: 0,
      cost_usd: 0,
      retry_of: null,
    };
    botTasksMock.mockResolvedValueOnce([]).mockResolvedValue([runningTask]);
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    const input = await screen.findByLabelText('Message Triage');
    await user.type(input, 'Ping');
    await user.click(screen.getByRole('button', { name: 'Send message' }));

    await waitFor(() => expect(botRunMock).toHaveBeenCalledWith('b1', 'Ping'));
    expect((await screen.findAllByText('Starting the run')).length).toBeGreaterThan(0);
    expect(screen.getAllByText('Ping').length).toBeGreaterThan(0);
    expect(input).toHaveValue('');
  });

  it('queues a follow-up message while a run is active and lets it be removed', async () => {
    const user = userEvent.setup();
    const runningTask = {
      id: 'task-1',
      bot_id: 'b1',
      thread_id: 't-bot',
      session_id: 's2',
      prompt: 'Ping',
      status: 'running',
      error: null,
      created_at_ms: NOW,
      started_at_ms: NOW,
      ended_at_ms: null,
      prompt_tokens: 0,
      completion_tokens: 0,
      cost_usd: 0,
      retry_of: null,
    };
    botTasksMock.mockResolvedValueOnce([]).mockResolvedValue([runningTask]);
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    const input = await screen.findByLabelText('Message Triage');
    await user.type(input, 'Ping');
    await user.click(screen.getByRole('button', { name: 'Send message' }));
    await waitFor(() => expect(botRunMock).toHaveBeenCalledWith('b1', 'Ping'));

    await user.type(input, 'Then check the logs');
    const queueButton = await screen.findByRole('button', { name: 'Queue message' });
    await user.click(queueButton);

    expect(await screen.findByText('Then check the logs')).toBeInTheDocument();
    expect(screen.getByLabelText('Queued messages')).toBeInTheDocument();
    expect(botRunMock).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: 'Remove queued message Then check the logs' }));
    expect(screen.queryByText('Then check the logs')).toBeNull();
  });

  it('shows live activity and lets the user stop a running crew task', async () => {
    const user = userEvent.setup();
    const runningTask = {
      id: 'task-1',
      bot_id: 'b1',
      thread_id: 't-bot',
      session_id: 's2',
      prompt: 'Ping',
      status: 'running',
      error: null,
      created_at_ms: NOW,
      started_at_ms: NOW,
      ended_at_ms: null,
      prompt_tokens: 0,
      completion_tokens: 0,
      cost_usd: 0,
      retry_of: null,
    };
    botTasksMock.mockResolvedValueOnce([]).mockResolvedValue([runningTask]);
    botCancelTaskMock.mockImplementation(async () => {
      botTasksMock.mockResolvedValue([{ ...runningTask, status: 'cancelled' }]);
      return true;
    });
    projectThreadMock.mockResolvedValue([
      {
        task_seq: 2,
        session_id: 's2',
        thread_id: 't-bot',
        dir: 'C:/default',
        goal: 'Ping',
        status: 'running',
        current_stage: 'tools',
        started_at_ms: NOW,
        ended_at_ms: null,
        turns_used: 2,
        files_changed: [],
        messages: [
          {
            seq: 1,
            role: 'assistant',
            content: '',
            ts: NOW,
            parts: {
              events: [
                { kind: 'tool', name: 'read_file', status: 'running' },
              ],
            },
          },
        ],
      },
    ]);
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    const input = await screen.findByLabelText('Message Triage');
    await user.type(input, 'Ping');
    await user.click(screen.getByRole('button', { name: 'Send message' }));

    expect((await screen.findAllByText('Running read_file')).length).toBeGreaterThan(0);
    const stopButtons = screen.getAllByRole('button', { name: 'Stop' });
    expect(stopButtons[0]).toBeEnabled();
    fireEvent.click(stopButtons[0]);
    await waitFor(() => expect(botCancelTaskMock).toHaveBeenCalledWith('task-1'));
  });

  it('toggles the crew management panel and edits the model', async () => {
    botListMock.mockResolvedValue([{ ...bot, provider: null, model: null }]);
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    expect(await screen.findByRole('complementary', { name: 'Triage details' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Close crew panel' }));
    expect(screen.queryByRole('complementary', { name: 'Triage details' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Open crew panel' }));
    expect(screen.getByRole('complementary', { name: 'Triage details' })).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Crew model' }));
    expect(await screen.findByRole('dialog', { name: 'Choose a model' })).toBeInTheDocument();
    fireEvent.click(await screen.findByRole('option', { name: 'GPT-5' }));
    await waitFor(() =>
      expect(botUpdateMock).toHaveBeenCalledWith('b1', {
        provider: 'openai',
        model: 'gpt-5',
        effort: null,
        variant: null,
      }),
    );
  });

  it('searches crew models and can return the bot to the default model', async () => {
    botListMock.mockResolvedValue([{ ...bot, provider: null, model: null }]);
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    fireEvent.click(await screen.findByRole('button', { name: 'Crew model' }));
    const search = await screen.findByLabelText('Search models');
    fireEvent.change(search, { target: { value: 'gpt' } });
    expect(await screen.findByRole('option', { name: 'GPT-5' })).toBeInTheDocument();
    fireEvent.change(search, { target: { value: 'no-such-model' } });
    expect(screen.getByText(/No models match/)).toBeInTheDocument();
    fireEvent.change(search, { target: { value: '' } });
    fireEvent.click(screen.getByRole('option', { name: 'Default model' }));
    await waitFor(() =>
      expect(botUpdateMock).toHaveBeenCalledWith('b1', {
        provider: null,
        model: null,
        effort: null,
        variant: null,
      }),
    );
  });

  it('sets thinking effort, a backup model chain, and a per-thread override', async () => {
    providerListModelsMock.mockResolvedValue({
      source: 'live',
      models: [
        {
          id: 'gpt-5',
          name: 'GPT-5',
          supports_thinking: true,
          thinking_levels: ['low', 'high'],
        },
      ],
    });
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    fireEvent.click(await screen.findByRole('button', { name: 'Crew model' }));
    expect(await screen.findByRole('group', { name: 'Thinking level' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'high' }));
    await waitFor(() =>
      expect(botUpdateMock).toHaveBeenCalledWith('b1', {
        provider: 'openai',
        model: 'gpt-5',
        effort: 'high',
        variant: null,
      }),
    );

    fireEvent.click(screen.getByRole('button', { name: 'Add backup' }));
    fireEvent.click(await screen.findByRole('option', { name: 'GPT-5' }));
    await waitFor(() =>
      expect(botUpdateMock).toHaveBeenCalledWith('b1', {
        fallback_models: [{ provider: 'openai', model: 'gpt-5' }],
      }),
    );

    fireEvent.click(screen.getByRole('button', { name: 'Thread model' }));
    fireEvent.click(await screen.findByRole('option', { name: 'GPT-5' }));
    await waitFor(() =>
      expect(botSetThreadModelMock).toHaveBeenCalledWith('b1', 't-bot', {
        provider: 'openai',
        model: 'gpt-5',
        effort: null,
        variant: null,
      }),
    );
  });

  it('changes a crew avatar from the sidebar row and persists it through botUpdate', async () => {
    botUpdateMock.mockImplementation(async (id: string, patch: Record<string, unknown>) => ({
      ...bot,
      id,
      ...patch,
    }));
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    const triggers = await screen.findAllByRole('button', { name: 'Change avatar for Triage' });
    fireEvent.click(triggers[0]);
    expect(await screen.findByRole('button', { name: 'Coder' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Coder' }));
    await waitFor(() =>
      expect(botUpdateMock).toHaveBeenCalledWith('b1', { avatar: 'crew-purple-coder' }),
    );
  });

  it('shows account usage limits in the crew panel', async () => {
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    fireEvent.click(await screen.findByRole('tab', { name: 'Usage' }));
    expect(await screen.findByText('Weekly limit')).toBeInTheDocument();
    expect(screen.getByText('56% used')).toBeInTheDocument();
  });

  it('switches crew members from the list and shows recent runs', async () => {
    botListMock.mockResolvedValue([
      bot,
      { ...bot, id: 'b2', name: 'Reviewer', persona: 'Reviews diffs', thread_id: null, avatar: 'ember-idle' },
    ]);
    botTasksMock.mockResolvedValue([
      { id: 'task-1', bot_id: 'b1', thread_id: 't-bot', session_id: 's1', prompt: 'Check login', status: 'completed', error: null, created_at_ms: NOW, started_at_ms: NOW, ended_at_ms: NOW + 100, prompt_tokens: 0, completion_tokens: 0, cost_usd: 0, retry_of: null },
    ]);
    render(<BotsWorkspace initialBotId="b1" runningThreadIds={new Set()} />);

    fireEvent.click(await screen.findByRole('tab', { name: 'Advanced' }));
    expect(await screen.findByText('Check login')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Reviewer' }));

    expect(await screen.findByRole('heading', { level: 1, name: 'Reviewer' })).toBeInTheDocument();
    expect(screen.getByText(/Start a conversation with/)).toBeInTheDocument();
  });
});
