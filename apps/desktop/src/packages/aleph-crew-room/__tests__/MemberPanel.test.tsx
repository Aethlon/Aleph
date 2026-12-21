import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CrewRoom, CrewRoomDetail } from '../../../lib/api/crewRooms';

const api = vi.hoisted(() => ({
  roomGet: vi.fn(),
  roomMemberUpdate: vi.fn(),
  roomRemoveMember: vi.fn(),
  roomAddMember: vi.fn(),
}));

vi.mock('../../../lib/api/crewRooms', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/crewRooms')>();
  return { ...actual, ...api };
});

const bots = vi.hoisted(() => ({
  botList: vi.fn(),
  botUpdate: vi.fn(),
  botCreate: vi.fn(),
}));

vi.mock('../../../lib/api/bots', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/bots')>();
  return { ...actual, ...bots };
});

const providers = vi.hoisted(() => ({
  providerList: vi.fn(),
  providerListModels: vi.fn(),
}));

vi.mock('../../../lib/api/providers', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/providers')>();
  return { ...actual, providerList: providers.providerList, providerListModels: providers.providerListModels };
});

import RoomDetail from '../RoomDetail';

const NOW = 1_700_000_000_000;

const ROOM: CrewRoom = {
  id: 'room-1',
  name: 'Release room',
  objective: 'Ship the release',
  kind: 'feature',
  status: 'running',
  workspace_dir: 'C:/work/proj',
  worktree_dir: null,
  branch: 'main',
  lead_bot_id: 'sub-1',
  progress: 50,
  latest_update: null,
  created_at_ms: NOW - 10_000,
  updated_at_ms: NOW - 1_000,
  ended_at_ms: null,
  members_count: 2,
  active_agents: 0,
  tasks_total: 0,
  tasks_done: 0,
  blockers_count: 0,
  provider: null,
  model: null,
};

const BOT = {
  id: 'sub-1',
  name: 'sub-1',
  persona: 'Keep replies short.',
  kind: 'crew',
  provider: 'opencode-go' as string | null,
  model: 'subq-savant-1.4-free' as string | null,
  dir: 'C:/work/proj',
  thread_id: null,
  max_turns: null,
  enabled: true,
  created_at_ms: NOW,
  updated_at_ms: NOW,
  last_run_at_ms: null,
  avatar: 'prism-idle',
  memory_enabled: true,
  memory_notes: 'Waits for the lead.',
  permission_level: 'edits' as const,
  allowed_tools: [] as string[],
  denied_tools: [] as string[],
};

function makeDetail(): CrewRoomDetail {
  return {
    room: ROOM,
    members: [
      { room_id: ROOM.id, bot_id: 'sub-1', name: 'sub-1', role: 'lead', status: 'active', joined_at_ms: NOW },
      { room_id: ROOM.id, bot_id: 'sub-2', name: 'sub-2', role: 'member', status: 'idle', joined_at_ms: NOW },
    ],
    tasks: [],
    events: [],
    verifications: [],
    changes: [],
    artifacts: [],
  };
}

function renderRoom(activeTab: 'conversation' | 'agents' = 'agents') {
  return render(
    <RoomDetail
      detail={makeDetail()}
      activeTab={activeTab}
      onTabChange={() => {}}
      busyAction={null}
      onDelegate={() => {}}
      onComplete={() => {}}
      onCancel={() => {}}
      onRefresh={() => {}}
      onDetail={() => {}}
      onTaskSaved={() => {}}
      onChanges={() => {}}
      onOpenArtifacts={() => {}}
    />,
  );
}

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  api.roomGet.mockResolvedValue(makeDetail());
  api.roomMemberUpdate.mockResolvedValue({ ...makeDetail().members[0], role: 'reviewer' });
  api.roomRemoveMember.mockResolvedValue(true);
  bots.botList.mockResolvedValue([BOT]);
  bots.botUpdate.mockImplementation((_id: string, patch: Record<string, unknown>) =>
    Promise.resolve({ ...BOT, ...patch }),
  );
  providers.providerList.mockResolvedValue([
    { provider: 'opencode-go', name: 'OpenCode Go', has_key: true, base_url: null, model: null },
  ]);
  providers.providerListModels.mockResolvedValue({
    provider: 'opencode-go',
    source: 'preset',
    models: [{ id: 'subq-savant-1.4-free', name: 'SubQ Savant 1.4 Free', free: true }],
  });
});

describe('crew member inspector', () => {
  it('opens beside the conversation from an agents-panel avatar', async () => {
    const user = userEvent.setup();
    renderRoom();
    const agents = await screen.findByRole('list', { name: 'Room agents' });
    await user.click(within(agents).getByRole('button', { name: 'Open sub-1 details' }));

    const drawer = await screen.findByRole('complementary', { name: 'sub-1 details' });
    expect(within(drawer).getByRole('tab', { name: 'Details' })).toHaveAttribute('aria-selected', 'true');
    await waitFor(() => expect(within(drawer).getByLabelText('Name')).toHaveValue('sub-1'));
    expect(within(drawer).getByLabelText('Role in room')).toHaveValue('lead');
    expect(within(drawer).getByLabelText('Instructions')).toHaveValue('Keep replies short.');
    // The drawer is a sibling of the conversation panel, never an overlay.
    expect(drawer.closest('.haru-room-panel')).toBeNull();
    expect(drawer.parentElement?.className).toContain('haru-room-detail-body');
  });

  it('saves the bot profile and the room role together', async () => {
    const user = userEvent.setup();
    renderRoom();
    const agents = await screen.findByRole('list', { name: 'Room agents' });
    await user.click(within(agents).getByRole('button', { name: 'Open sub-1 details' }));
    const drawer = await screen.findByRole('complementary', { name: 'sub-1 details' });
    await waitFor(() => expect(within(drawer).getByLabelText('Name')).toHaveValue('sub-1'));

    const role = within(drawer).getByLabelText('Role in room');
    await user.clear(role);
    await user.type(role, 'reviewer');
    await user.click(within(drawer).getByRole('button', { name: 'Save changes' }));

    await waitFor(() =>
      expect(bots.botUpdate).toHaveBeenCalledWith(
        'sub-1',
        expect.objectContaining({ name: 'sub-1', permission_level: 'edits' }),
      ),
    );
    await waitFor(() => expect(api.roomMemberUpdate).toHaveBeenCalledWith('room-1', 'sub-1', 'reviewer'));
    expect(await within(drawer).findByText('Saved.')).toBeInTheDocument();
  });

  it('removes the member from the advanced tab and closes the drawer', async () => {
    const user = userEvent.setup();
    renderRoom();
    const agents = await screen.findByRole('list', { name: 'Room agents' });
    await user.click(within(agents).getByRole('button', { name: 'Open sub-2 details' }));
    const drawer = await screen.findByRole('complementary', { name: 'sub-2 details' });
    await user.click(within(drawer).getByRole('tab', { name: 'Advanced' }));
    await user.click(within(drawer).getByRole('button', { name: 'Remove from room' }));

    await waitFor(() => expect(api.roomRemoveMember).toHaveBeenCalledWith('room-1', 'sub-2'));
    await waitFor(() => expect(screen.queryByRole('complementary', { name: 'sub-2 details' })).not.toBeInTheDocument());
  });
});
