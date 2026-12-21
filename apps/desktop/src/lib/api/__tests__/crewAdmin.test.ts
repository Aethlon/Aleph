import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  crewBackupExport,
  crewBackupImport,
  crewProfileExport,
  crewProfileImport,
  crewSyncLocalBot,
} from '../crewAdmin';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('crewAdmin api', () => {
  it('syncs a local crew profile to the server', async () => {
    await crewSyncLocalBot('bot-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_sync_local_bot', { botId: 'bot-1' });
  });

  it('exports and imports a single profile', async () => {
    await crewProfileExport('bot-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_profile_export', { botId: 'bot-1' });

    await crewProfileImport('{"name":"Reviewer"}', 'C:/work/haru');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_profile_import', {
      json: '{"name":"Reviewer"}',
      dir: 'C:/work/haru',
    });
  });

  it('exports and imports a full backup', async () => {
    await crewBackupExport();
    expect(invokeMock).toHaveBeenLastCalledWith('crew_backup_export', {});

    await crewBackupImport('{"bots":[]}');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_backup_import', {
      json: '{"bots":[]}',
    });
  });
});
