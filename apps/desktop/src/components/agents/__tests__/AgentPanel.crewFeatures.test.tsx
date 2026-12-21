import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { BotsPanel } from '../AgentPanel';
import type { BotProfile } from '../../../lib/api/bots';

const { invokeMock, writeTextMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  writeTextMock: vi.fn(),
}));

vi.mock('../../../lib/transport', async (importOriginal) => ({
  ...await importOriginal<typeof import('../../../lib/transport')>(),
  invoke: (cmd: string, args?: Record<string, unknown>) => invokeMock(cmd, args),
}));

vi.mock('../../../lib/windowAgent', () => ({
  openAgentWindow: vi.fn(() => Promise.resolve(true)),
  openBotThreadInAgent: vi.fn(() => Promise.resolve(true)),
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
    memory_enabled: true,
    memory_notes: '',
    permission_level: 'ask',
    allowed_tools: [],
    denied_tools: [],
    ...overrides,
  };
}

interface MemoryFactState {
  id: string;
  bot_id: string;
  key: string;
  value: string;
  source: string;
  confidence: number;
  verified: boolean;
  provenance: string;
  created_at_ms: number;
}

interface RoomState {
  id: string;
  name: string;
  topic: string;
  dir: string;
  member_bot_ids: string[];
  created_at_ms: number;
}

interface MessageState {
  id: string;
  room_id: string;
  from_bot_id: string;
  to_bot_id: string | null;
  content: string;
  wake: boolean;
  created_at_ms: number;
}

interface ArtifactState {
  id: string;
  bot_id: string;
  room_id: string | null;
  title: string;
  kind: string;
  content: string;
  provenance: string;
  created_at_ms: number;
}

function setupInvoke() {
  const bots = [
    bot(),
    bot({ id: 'bot-2', name: 'Scout', kind: 'research', dir: 'C:/work/haru' }),
  ];
  let facts: MemoryFactState[] = [
    {
      id: 'fact-1',
      bot_id: 'bot-1',
      key: 'preferred test command',
      value: 'npm run test',
      source: 'user',
      confidence: 1,
      verified: true,
      provenance: 'user',
      created_at_ms: Date.now() - 60_000,
    },
  ];
  const journal = [
    {
      id: 'journal-1',
      bot_id: 'bot-1',
      op: 'remember',
      fact_id: 'fact-old',
      before_json: null,
      after_json: JSON.stringify({ key: 'old-fact', value: 'old value' }),
      reason: 'manual edit',
      source: 'user',
      created_at_ms: Date.now() - 120_000,
    },
  ];
  let rooms: RoomState[] = [
    {
      id: 'room-1',
      name: 'Release triage',
      topic: 'Ship blockers',
      dir: 'C:/work/haru',
      member_bot_ids: ['bot-1'],
      created_at_ms: Date.now() - 60_000,
    },
  ];
  let messages: MessageState[] = [
    {
      id: 'msg-1',
      room_id: 'room-1',
      from_bot_id: 'bot-2',
      to_bot_id: null,
      content: 'hello room',
      wake: false,
      created_at_ms: Date.now() - 30_000,
    },
  ];
  let artifacts: ArtifactState[] = [
    {
      id: 'artifact-1',
      bot_id: 'bot-1',
      room_id: null,
      title: 'Release checklist',
      kind: 'note',
      content: 'Run the release tests.',
      provenance: 'user',
      created_at_ms: Date.now() - 40_000,
    },
  ];
  const audits = [
    {
      id: 'audit-1',
      bot_id: 'bot-1',
      action: 'edit',
      tool: 'write_to_file',
      decision: 'allow',
      reason: 'allowed edit',
      created_at_ms: Date.now() - 15_000,
    },
  ];
  let diagnosticsCalls = 0;

  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case 'bot_list':
        return bots;
      case 'bot_tasks':
        return [];
      case 'scheduled_tasks_list':
        return [];
      case 'crew_memory_list':
        return facts;
      case 'crew_memory_remember': {
        const input = args as { botId: string; key: string; value: string; source: string; confidence: number };
        const created: MemoryFactState = {
          id: `fact-${facts.length + 1}`,
          bot_id: input.botId,
          key: input.key,
          value: input.value,
          source: input.source,
          confidence: input.confidence,
          verified: true,
          provenance: input.source,
          created_at_ms: Date.now(),
        };
        facts = [...facts, created];
        return created;
      }
      case 'crew_memory_forget': {
        const { keyOrId } = args as { keyOrId: string };
        facts = facts.filter((fact) => fact.id !== keyOrId && fact.key !== keyOrId);
        return true;
      }
      case 'crew_memory_journal':
        return journal;
      case 'crew_memory_undo':
        return true;
      case 'crew_audit_list':
        return audits;
      case 'crew_diagnostics':
        diagnosticsCalls += 1;
        return {
          bot_id: 'bot-1',
          name: 'Reviewer',
          enabled: true,
          dir: 'C:/work/haru',
          dir_exists: true,
          provider: 'opencode-go',
          provider_available: true,
          provider_status: 'ready',
          tasks_total: 2,
          tasks_failed: 1,
          memory_count: 1,
          audit_count: 1,
          issues: ['memory store is empty'],
        };
      case 'crew_room_list':
        return rooms;
      case 'crew_room_create': {
        const input = args as { name: string; topic: string; dir: string; memberBotIds: string[] };
        const created: RoomState = {
          id: `room-${rooms.length + 1}`,
          name: input.name,
          topic: input.topic,
          dir: input.dir,
          member_bot_ids: input.memberBotIds,
          created_at_ms: Date.now(),
        };
        rooms = [...rooms, created];
        return created;
      }
      case 'crew_room_messages': {
        const { roomId } = args as { roomId: string };
        return messages.filter((message) => message.room_id === roomId);
      }
      case 'crew_message_send': {
        const input = args as {
          roomId: string;
          fromBotId: string;
          toBotId: string | null;
          content: string;
          wake: boolean;
        };
        const created: MessageState = {
          id: `msg-${messages.length + 1}`,
          room_id: input.roomId,
          from_bot_id: input.fromBotId,
          to_bot_id: input.toBotId,
          content: input.content,
          wake: input.wake,
          created_at_ms: Date.now(),
        };
        messages = [...messages, created];
        return created;
      }
      case 'crew_artifact_list':
        return artifacts;
      case 'crew_artifact_create': {
        const input = args as {
          botId: string;
          roomId: string | null;
          title: string;
          kind: string;
          content: string;
          provenance: string;
        };
        const created: ArtifactState = {
          id: `artifact-${artifacts.length + 1}`,
          bot_id: input.botId,
          room_id: input.roomId,
          title: input.title,
          kind: input.kind,
          content: input.content,
          provenance: input.provenance,
          created_at_ms: Date.now(),
        };
        artifacts = [...artifacts, created];
        return created;
      }
      case 'crew_sync_local_bot':
        return { action: 'updated', remote_agent_id: 'remote-1', remote_name: 'Reviewer' };
      case 'crew_profile_export':
        return '{"name":"Reviewer"}';
      case 'crew_profile_import':
        return { id: 'bot-3', name: 'Imported' };
      case 'crew_backup_export':
        return '{"bots":[]}';
      case 'crew_backup_import':
        return 1;
      default:
        return null;
    }
  });

  return { diagnosticsCalls: () => diagnosticsCalls };
}

function renderPanel() {
  const onNotice = vi.fn();
  render(<BotsPanel projectPath="/project" onNotice={onNotice} />);
  return { onNotice };
}

beforeEach(() => {
  vi.clearAllMocks();
  writeTextMock.mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', {
    value: { writeText: writeTextMock },
    configurable: true,
  });
  setupInvoke();
});

describe('AgentPanel crew feature panels', () => {
  it('lists, adds, forgets and journals crew memory facts', async () => {
    const { onNotice } = renderPanel();

    fireEvent.click(await screen.findByRole('button', { name: 'Memory for Reviewer' }));
    expect(await screen.findByText('preferred test command')).toBeInTheDocument();
    expect(screen.getByText('npm run test')).toBeInTheDocument();
    expect(screen.getByText('verified')).toBeInTheDocument();
    expect(screen.getByText('user')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Memory key for Reviewer'), { target: { value: 'style' } });
    fireEvent.change(screen.getByLabelText('Memory value for Reviewer'), { target: { value: 'terse' } });
    fireEvent.click(screen.getByRole('button', { name: 'Add memory fact for Reviewer' }));

    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_memory_remember', {
      botId: 'bot-1',
      key: 'style',
      value: 'terse',
      source: 'user',
      confidence: 1,
    }));
    expect(await screen.findByText('style')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Forget memory fact preferred test command' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_memory_forget', {
      botId: 'bot-1',
      keyOrId: 'fact-1',
    }));
    await waitFor(() => expect(screen.queryByText('preferred test command')).toBeNull());

    fireEvent.click(screen.getByRole('button', { name: 'Toggle memory journal for Reviewer' }));
    expect(await screen.findByText('old-fact')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Undo journal entry journal-1' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_memory_undo', {
      journalId: 'journal-1',
    }));
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith('Memory change undone.'));
  });

  it('shows audit entries in Activity and diagnostics with refresh', async () => {
    const { diagnosticsCalls } = setupInvoke();
    renderPanel();

    fireEvent.click(await screen.findByRole('button', { name: 'Activity for Reviewer' }));
    expect(await screen.findByText('allowed edit')).toBeInTheDocument();
    expect(screen.getByText('allow')).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith('crew_audit_list', { botId: 'bot-1', limit: 25 });

    const auditCallsBefore = invokeMock.mock.calls.filter(([cmd]) => cmd === 'crew_audit_list').length;
    fireEvent.click(screen.getByRole('button', { name: 'Refresh activity for Reviewer' }));
    await waitFor(() => {
      const auditCalls = invokeMock.mock.calls.filter(([cmd]) => cmd === 'crew_audit_list').length;
      expect(auditCalls).toBeGreaterThan(auditCallsBefore);
    });

    fireEvent.click(screen.getByRole('button', { name: 'Diagnostics for Reviewer' }));
    expect(await screen.findByText(/2 tasks/)).toBeInTheDocument();
    expect(screen.getByText('memory store is empty')).toBeInTheDocument();
    expect(diagnosticsCalls()).toBe(1);

    fireEvent.click(screen.getByRole('button', { name: 'Refresh diagnostics for Reviewer' }));
    await waitFor(() => expect(diagnosticsCalls()).toBe(2));
  });

  it('creates rooms, opens messages, sends a message and creates artifacts', async () => {
    renderPanel();

    fireEvent.click(await screen.findByRole('button', { name: 'Rooms for Reviewer' }));
    expect(await screen.findByText('Release triage')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Room name for Reviewer'), { target: { value: 'Standup' } });
    fireEvent.change(screen.getByLabelText('Room topic for Reviewer'), { target: { value: 'Daily sync' } });
    fireEvent.click(screen.getByLabelText('Include Scout in room'));
    fireEvent.click(screen.getByRole('button', { name: 'Create room for Reviewer' }));

    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_room_create', {
      name: 'Standup',
      topic: 'Daily sync',
      dir: 'C:/work/haru',
      memberBotIds: ['bot-1', 'bot-2'],
    }));
    expect(await screen.findByText('Standup')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Open room Release triage' }));
    expect(await screen.findByText('hello room')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Message for room Release triage'), { target: { value: 'ship it' } });
    fireEvent.change(screen.getByLabelText('Message recipient for Reviewer'), { target: { value: 'bot-2' } });
    fireEvent.click(screen.getByLabelText('Wake recipient for Reviewer'));
    fireEvent.click(screen.getByRole('button', { name: 'Send message as Reviewer' }));

    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_message_send', {
      roomId: 'room-1',
      fromBotId: 'bot-1',
      toBotId: 'bot-2',
      content: 'ship it',
      wake: true,
    }));
    const messagesRegion = screen.getByRole('region', { name: 'Messages in Release triage' });
    expect(await within(messagesRegion).findByText('ship it')).toBeInTheDocument();
    expect(within(messagesRegion).getAllByText('Scout').length).toBeGreaterThanOrEqual(1);

    fireEvent.click(screen.getByRole('button', { name: 'Artifacts for Reviewer' }));
    expect(await screen.findByText('Release checklist')).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Artifact title for Reviewer'), { target: { value: 'Notes' } });
    fireEvent.change(screen.getByLabelText('Artifact kind for Reviewer'), { target: { value: 'report' } });
    fireEvent.change(screen.getByLabelText('Artifact content for Reviewer'), { target: { value: 'All good' } });
    fireEvent.click(screen.getByRole('button', { name: 'Add artifact for Reviewer' }));

    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_artifact_create', {
      botId: 'bot-1',
      roomId: null,
      title: 'Notes',
      kind: 'report',
      content: 'All good',
      provenance: 'user',
    }));
    expect(await screen.findByText('Notes')).toBeInTheDocument();
  });

  it('syncs, exports/imports profiles and exports/imports backups', async () => {
    const { onNotice } = renderPanel();

    fireEvent.click(await screen.findByRole('button', { name: 'Admin for Reviewer' }));

    fireEvent.click(screen.getByRole('button', { name: 'Sync Reviewer to server' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_sync_local_bot', { botId: 'bot-1' }));
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith("Updated 'Reviewer' on the server."));

    fireEvent.click(screen.getByRole('button', { name: 'Export profile for Reviewer' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_profile_export', { botId: 'bot-1' }));
    await waitFor(() => expect(writeTextMock).toHaveBeenCalledWith('{"name":"Reviewer"}'));
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith("Copied profile JSON for 'Reviewer' to clipboard."));
    expect(screen.getByLabelText('Exported profile JSON for Reviewer')).toHaveValue('{"name":"Reviewer"}');

    fireEvent.change(screen.getByLabelText('Import profile JSON for Reviewer'), { target: { value: '{bad' } });
    fireEvent.click(screen.getByRole('button', { name: 'Import profile for Reviewer' }));
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith(expect.stringMatching(/invalid JSON/)));
    expect(invokeMock).not.toHaveBeenCalledWith('crew_profile_import', expect.anything());

    fireEvent.change(screen.getByLabelText('Import profile JSON for Reviewer'), {
      target: { value: '{"name":"Scout"}' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Import profile for Reviewer' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_profile_import', {
      json: '{"name":"Scout"}',
      dir: 'C:/work/haru',
    }));
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith("Imported profile into 'C:/work/haru'."));

    fireEvent.click(screen.getByRole('button', { name: 'Export backup for Reviewer' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_backup_export', {}));
    await waitFor(() => expect(screen.getByLabelText('Backup JSON for Reviewer')).toHaveValue('{"bots":[]}'));

    fireEvent.change(screen.getByLabelText('Backup JSON for Reviewer'), {
      target: { value: '{"bots":[1]}' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Import backup for Reviewer' }));
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('crew_backup_import', {
      json: '{"bots":[1]}',
    }));
    await waitFor(() => expect(onNotice).toHaveBeenCalledWith('Imported 1 profile from backup.'));
  });
});
