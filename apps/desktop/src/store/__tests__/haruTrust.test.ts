import { beforeEach, describe, expect, it, vi } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { useHaruStore, type Project } from '../haruStore';

function project(trusted = false): Project {
  return {
    id: 'p1',
    name: 'demo',
    path: 'C:/demo',
    added_at: 1,
    last_opened_at: 2,
    trusted,
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  const p = project(false);
  useHaruStore.setState({ projects: [p], currentProject: p, selectedProject: p });
});

describe('workspace trust', () => {
  it('writes the trust flag through the backend and updates every project slot', async () => {
    const trusted = project(true);
    invokeMock.mockResolvedValue(trusted);

    await useHaruStore.getState().setProjectTrusted('p1', true);

    expect(invokeMock).toHaveBeenCalledWith('set_project_trusted', { id: 'p1', trusted: true });
    expect(useHaruStore.getState().projects[0].trusted).toBe(true);
    expect(useHaruStore.getState().currentProject?.trusted).toBe(true);
    expect(useHaruStore.getState().selectedProject?.trusted).toBe(true);
  });

  it('leaves the store untouched when the backend rejects', async () => {
    invokeMock.mockRejectedValue(new Error('project not found'));

    await expect(useHaruStore.getState().setProjectTrusted('p1', true)).rejects.toThrow('project not found');
    expect(useHaruStore.getState().currentProject?.trusted).toBe(false);
  });
});
