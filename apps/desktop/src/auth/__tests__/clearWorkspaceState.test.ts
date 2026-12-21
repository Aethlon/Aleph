import { beforeEach, describe, expect, it } from 'vitest';
import { clearSensitiveWorkspaceState } from '../clearWorkspaceState';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import { useAgentPrefs } from '../../agent-window/prefs';
import { useAgentWindowStore } from '../../agent-window/agentStore';
import { useAgentRunStore } from '../../store/agentRunStore';

beforeEach(() => {
  localStorage.clear();
});

describe('clearSensitiveWorkspaceState', () => {
  it('removes sensitive caches and credentials while keeping appearance preferences', async () => {
    localStorage.setItem('haru-storage', JSON.stringify({ state: { theme: 'midnight' } }));
    localStorage.setItem('haru:profile', JSON.stringify({ name: 'Ada', email: 'ada@example.com' }));
    localStorage.setItem('haru:cloud-token', 'cloud-secret');
    localStorage.setItem('haru:cloud-control-url', 'https://cloud.example');
    localStorage.setItem('haru-agent-sessions-v1', JSON.stringify([{ prompt: 'secret work' }]));
    localStorage.setItem('haru:pending-open-project', JSON.stringify({ dir: 'C:/secret' }));
    localStorage.setItem('haru-xw:pending-bot-thread', JSON.stringify({ threadId: 't1' }));
    localStorage.setItem('haru:artifacts:abc', JSON.stringify([{ title: 'plan' }]));
    const themeBefore = useStore.getState().theme;

    await clearSensitiveWorkspaceState();

    expect(localStorage.getItem('haru-storage')).not.toBeNull();
    expect(useStore.getState().theme).toBe(themeBefore);
    expect(localStorage.getItem('haru:profile')).toBeNull();
    expect(localStorage.getItem('haru:cloud-token')).toBeNull();
    expect(localStorage.getItem('haru:cloud-control-url')).toBeNull();
    expect(localStorage.getItem('haru-agent-sessions-v1')).toBeNull();
    expect(localStorage.getItem('haru:pending-open-project')).toBeNull();
    expect(localStorage.getItem('haru-xw:pending-bot-thread')).toBeNull();
    expect(localStorage.getItem('haru:artifacts:abc')).toBeNull();
  });

  it('resets workspace stores without touching theme preferences', async () => {
    const themeBefore = useStore.getState().theme;
    useHaruStore.setState({
      projects: [
        {
          id: 'p1',
          name: 'Secret project',
          path: 'C:/secret',
          added_at: 1,
          last_opened_at: 2,
        },
      ],
      currentProject: {
        id: 'p1',
        name: 'Secret project',
        path: 'C:/secret',
        added_at: 1,
        last_opened_at: 2,
      },
      searchResults: [{ file_path: 'secret.ts', score: 1, matches: [] }],
    });
    useAgentPrefs.setState({
      lastProjectPath: 'C:/secret',
      lastThreadId: 'thread-secret',
      drafts: { 'thread-secret': 'private draft' },
      reviewComments: { 'thread-secret': [] },
    });
    useAgentWindowStore.setState({
      sessions: [
        {
          session_id: 's1',
          dir: 'C:/secret',
          prompt: 'private prompt',
          status: 'completed',
        } as never,
      ],
      openConversationId: 'thread-secret',
    });
    useAgentRunStore.setState({
      runs: [
        {
          id: 'r1',
          dir: 'C:/secret',
          projectName: 'Secret project',
          goal: 'private goal',
          kind: 'research',
          status: 'completed',
          turnsUsed: 1,
          timeMs: 10,
          startedAt: 1,
          source: 'spawn',
        },
      ],
    });

    await clearSensitiveWorkspaceState();

    expect(useHaruStore.getState().projects).toEqual([]);
    expect(useHaruStore.getState().currentProject).toBeNull();
    expect(useHaruStore.getState().searchResults).toEqual([]);
    expect(useStore.getState().theme).toBe(themeBefore);
    expect(useAgentPrefs.getState().lastProjectPath).toBeNull();
    expect(useAgentPrefs.getState().lastThreadId).toBeNull();
    expect(useAgentPrefs.getState().drafts).toEqual({});
    expect(useAgentWindowStore.getState().sessions).toEqual([]);
    expect(useAgentWindowStore.getState().openConversationId).toBeNull();
    expect(useAgentRunStore.getState().runs).toEqual([]);
  });
});
