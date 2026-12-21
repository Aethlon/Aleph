import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewRoom, CrewRoomDetail } from '../../../lib/api/crewRooms';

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
  roomSettingsUpdate: vi.fn(),
}));

vi.mock('../../../lib/api/crewRooms', () => api);

const providers = vi.hoisted(() => ({
  providerList: vi.fn(),
  providerListModels: vi.fn(),
}));

vi.mock('../../../lib/api/providers', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/providers')>();
  return {
    ...actual,
    providerList: providers.providerList,
    providerListModels: providers.providerListModels,
  };
});

import RoomsWorkspace from '../RoomsWorkspace';

const NOW = 1_700_000_000_000;

type CatalogModel = {
  id: string;
  name?: string;
  supports_thinking: boolean;
  thinking_levels: string[];
};

const model = (id: string, name = id): CatalogModel => ({
  id,
  name,
  supports_thinking: false,
  thinking_levels: [],
});

const CATALOGS: Record<string, CatalogModel[]> = {
  opencode: [model('kimi-k3', 'Kimi K3'), model('cat-jam-free', 'Cat Jam')],
  anthropic: [model('claude-sonnet-4-5', 'Claude Sonnet 4.5')],
  'local-llama': [],
};

function makeRoom(over: Partial<CrewRoom> = {}): CrewRoom {
  return {
    id: 'room-1',
    name: 'Release room',
    objective: 'Ship the release',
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
    members_count: 1,
    active_agents: 0,
    tasks_total: 0,
    tasks_done: 0,
    blockers_count: 0,
    provider: null,
    model: null,
    ...over,
  };
}

const ROOM = makeRoom();

function makeDetail(room: CrewRoom): CrewRoomDetail {
  return {
    room,
    members: [
      {
        room_id: room.id,
        bot_id: 'bot-1',
        name: 'Nova',
        role: 'lead',
        status: 'active',
        joined_at_ms: NOW,
      },
    ],
    tasks: [],
    events: [],
    verifications: [],
    changes: [],
    artifacts: [],
  };
}

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  api.roomList.mockResolvedValue([ROOM]);
  api.roomGet.mockResolvedValue(makeDetail(ROOM));
  api.roomSettingsUpdate.mockImplementation(
    (_roomId: string, settings: { provider: string | null; model: string | null }) =>
      Promise.resolve({ ...ROOM, provider: settings.provider, model: settings.model }),
  );
  providers.providerList.mockResolvedValue([
    { provider: 'opencode', name: 'OpenCode', has_key: true, base_url: null, model: null },
    { provider: 'anthropic', name: 'Anthropic', has_key: true, base_url: null, model: null },
  ]);
  providers.providerListModels.mockImplementation((provider: string) =>
    Promise.resolve({ models: CATALOGS[provider] ?? [], source: 'live' as const }),
  );
});

async function openSettings(user: ReturnType<typeof userEvent.setup>) {
  render(<RoomsWorkspace initialRoomId="room-1" />);
  await screen.findByRole('heading', { name: 'Release room' });
  await user.click(screen.getByRole('button', { name: 'Room details' }));
  const section = screen.getByRole('region', { name: 'Room settings' });
  await within(section).findByRole('option', { name: 'OpenCode' });
  return section;
}

describe('room settings', () => {
  it('saves the provider and model override from the model select', async () => {
    const user = userEvent.setup();
    const section = await openSettings(user);

    // Missing runtime fields degrade to the pickers with no current value.
    const providerSelect = within(section).getByLabelText('Room provider');
    expect(providerSelect).toHaveValue('');
    const modelSelect = within(section).getByLabelText('Room model');
    expect(modelSelect).toHaveValue('');
    expect(within(modelSelect).getByRole('option', { name: 'Default model' })).toBeInTheDocument();

    await user.selectOptions(providerSelect, 'opencode');
    await within(section).findByRole('option', { name: 'Cat Jam' });
    await user.selectOptions(within(section).getByLabelText('Room model'), 'cat-jam-free');
    await user.click(within(section).getByRole('button', { name: 'Save' }));

    await waitFor(() =>
      expect(api.roomSettingsUpdate).toHaveBeenCalledWith('room-1', {
        provider: 'opencode',
        model: 'cat-jam-free',
      }),
    );
    expect(await screen.findByText('Saved.')).toBeInTheDocument();
  });

  it('shows a saved override and clears it', async () => {
    const configured = makeRoom({ provider: 'opencode', model: 'kimi-k3' });
    api.roomGet.mockResolvedValue(makeDetail(configured));
    api.roomSettingsUpdate.mockResolvedValue({ ...configured, provider: null, model: null });

    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-1" />);
    await screen.findByRole('heading', { name: 'Release room' });
    await user.click(screen.getByRole('button', { name: 'Room details' }));
    const section = screen.getByRole('region', { name: 'Room settings' });

    await waitFor(() => expect(within(section).getByLabelText('Room provider')).toHaveValue('opencode'));
    expect(within(section).getByLabelText('Room model')).toHaveValue('kimi-k3');

    await user.click(within(section).getByRole('button', { name: 'Clear' }));

    await waitFor(() =>
      expect(api.roomSettingsUpdate).toHaveBeenCalledWith('room-1', {
        provider: null,
        model: null,
      }),
    );
    expect(await screen.findByText('Cleared.')).toBeInTheDocument();
    await waitFor(() => expect(within(section).getByLabelText('Room provider')).toHaveValue(''));
    expect(within(section).getByLabelText('Room model')).toHaveValue('');
  });

  it('resets the model when the new provider does not offer it', async () => {
    api.roomGet.mockResolvedValue(makeDetail(makeRoom({ provider: 'opencode', model: 'kimi-k3' })));

    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-1" />);
    await screen.findByRole('heading', { name: 'Release room' });
    await user.click(screen.getByRole('button', { name: 'Room details' }));
    const section = screen.getByRole('region', { name: 'Room settings' });

    const modelSelect = within(section).getByLabelText('Room model');
    await waitFor(() => expect(modelSelect).toHaveValue('kimi-k3'));

    await user.selectOptions(within(section).getByLabelText('Room provider'), 'anthropic');
    await within(section).findByRole('option', { name: 'Claude Sonnet 4.5' });

    await waitFor(() => expect(within(section).getByLabelText('Room model')).toHaveValue(''));
    expect(within(section).queryByRole('option', { name: 'Kimi K3' })).toBeNull();
  });

  it('keeps a saved provider and model selectable when the catalog does not list them', async () => {
    api.roomGet.mockResolvedValue(makeDetail(makeRoom({ provider: 'local-llama', model: 'llama-3' })));

    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-1" />);
    await screen.findByRole('heading', { name: 'Release room' });
    await user.click(screen.getByRole('button', { name: 'Room details' }));
    const section = screen.getByRole('region', { name: 'Room settings' });

    const providerSelect = within(section).getByLabelText('Room provider');
    await waitFor(() => expect(providerSelect).toHaveValue('local-llama'));
    expect(within(providerSelect).getByRole('option', { name: 'local-llama' })).toBeInTheDocument();

    const modelSelect = within(section).getByLabelText('Room model');
    await waitFor(() => expect(modelSelect).toHaveValue('llama-3'));
    expect(within(modelSelect).getByRole('option', { name: 'llama-3' })).toBeInTheDocument();
    expect(within(section).getByText('No models listed for this provider.')).toBeInTheDocument();
  });

  it('falls back to a text input only when the catalog cannot be listed', async () => {
    api.roomGet.mockResolvedValue(makeDetail(makeRoom({ provider: 'opencode', model: 'kimi-k3' })));
    providers.providerListModels.mockResolvedValue({
      models: [],
      source: 'error',
      error: 'Catalog offline',
    });

    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-1" />);
    await screen.findByRole('heading', { name: 'Release room' });
    await user.click(screen.getByRole('button', { name: 'Room details' }));
    const section = screen.getByRole('region', { name: 'Room settings' });

    const input = await within(section).findByRole('textbox', { name: 'Room model' });
    expect(input).toHaveValue('kimi-k3');
    expect(within(section).getByText('Catalog offline')).toBeInTheDocument();
    expect(within(section).queryByRole('combobox', { name: 'Room model' })).toBeNull();

    await user.clear(input);
    await user.type(input, 'my-model');
    await user.click(within(section).getByRole('button', { name: 'Save' }));
    await waitFor(() =>
      expect(api.roomSettingsUpdate).toHaveBeenCalledWith('room-1', {
        provider: 'opencode',
        model: 'my-model',
      }),
    );
  });

  it('saves the local Claude Code text-only provider and model', async () => {
    const user = userEvent.setup();
    const section = await openSettings(user);
    const providerSelect = within(section).getByLabelText('Room provider');

    await user.selectOptions(providerSelect, 'crew-local-claude');
    const modelSelect = within(section).getByLabelText('Room model');
    await waitFor(() => expect(modelSelect).toHaveValue(''));
    await user.selectOptions(modelSelect, 'opus');
    await user.click(within(section).getByRole('button', { name: 'Save' }));

    await waitFor(() =>
      expect(api.roomSettingsUpdate).toHaveBeenCalledWith('room-1', {
        provider: 'crew-local-claude',
        model: 'opus',
      }),
    );
  });

  it('keeps the select with only the default option for an empty catalog', async () => {
    api.roomGet.mockResolvedValue(makeDetail(makeRoom({ provider: 'local-llama', model: null })));

    const user = userEvent.setup();
    render(<RoomsWorkspace initialRoomId="room-1" />);
    await screen.findByRole('heading', { name: 'Release room' });
    await user.click(screen.getByRole('button', { name: 'Room details' }));
    const section = screen.getByRole('region', { name: 'Room settings' });

    const modelSelect = within(section).getByLabelText('Room model');
    expect(modelSelect).toHaveValue('');
    await waitFor(() => expect(within(section).getByText('No models listed for this provider.')).toBeInTheDocument());
    expect(within(modelSelect).getAllByRole('option')).toHaveLength(1);
    expect(within(modelSelect).getByRole('option', { name: 'Default model' })).toBeInTheDocument();
  });
});
