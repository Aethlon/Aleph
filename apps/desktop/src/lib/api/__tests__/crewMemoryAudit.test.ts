import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  crewAuditList,
  crewDiagnostics,
  crewMemoryForget,
  crewMemoryJournal,
  crewMemoryList,
  crewMemoryRecall,
  crewMemoryRemember,
  crewMemoryUndo,
} from '../bots';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('crew memory api', () => {
  it('lists, remembers, forgets and recalls facts', async () => {
    await crewMemoryList('bot-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_memory_list', { botId: 'bot-1' });

    await crewMemoryRemember({
      botId: 'bot-1',
      key: 'style',
      value: 'terse',
      source: 'user',
      confidence: 0.9,
    });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_memory_remember', {
      botId: 'bot-1',
      key: 'style',
      value: 'terse',
      source: 'user',
      confidence: 0.9,
    });

    await crewMemoryRemember({ botId: 'bot-1', key: 'k', value: 'v' });
    expect(invokeMock).toHaveBeenLastCalledWith('crew_memory_remember', {
      botId: 'bot-1',
      key: 'k',
      value: 'v',
      source: 'user',
      confidence: 1,
    });

    await crewMemoryForget('bot-1', 'fact-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_memory_forget', {
      botId: 'bot-1',
      keyOrId: 'fact-1',
    });

    await crewMemoryRecall('bot-1', 'test command', 5);
    expect(invokeMock).toHaveBeenLastCalledWith('crew_memory_recall', {
      botId: 'bot-1',
      query: 'test command',
      limit: 5,
    });
  });

  it('reads the memory journal and undoes a change', async () => {
    await crewMemoryJournal('bot-1', 10);
    expect(invokeMock).toHaveBeenLastCalledWith('crew_memory_journal', {
      botId: 'bot-1',
      limit: 10,
    });

    await crewMemoryUndo('journal-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_memory_undo', {
      journalId: 'journal-1',
    });
  });
});

describe('crew audit and diagnostics api', () => {
  it('lists audit entries with a limit', async () => {
    await crewAuditList('bot-1', 25);
    expect(invokeMock).toHaveBeenLastCalledWith('crew_audit_list', {
      botId: 'bot-1',
      limit: 25,
    });
  });

  it('runs diagnostics for a crew member', async () => {
    await crewDiagnostics('bot-1');
    expect(invokeMock).toHaveBeenLastCalledWith('crew_diagnostics', { botId: 'bot-1' });
  });
});
