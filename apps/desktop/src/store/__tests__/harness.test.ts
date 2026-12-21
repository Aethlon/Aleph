import { describe, it, expect, beforeEach } from 'vitest';
import { useHaruStore, type Project } from '../haruStore';

describe('HARU Agentic Harness Unit Tests', () => {
  beforeEach(() => {
    useHaruStore.setState({
      projects: [],
      currentProject: null,
      selectedProject: null,
      indexingStatus: 'idle',
      indexerDetail: null,
      searchResults: [],
    });
  });

  it('initializes default haru store state correctly', () => {
    const state = useHaruStore.getState();
    expect(state.projects).toEqual([]);
    expect(state.currentProject).toBeNull();
    expect(state.indexingStatus).toBe('idle');
  });

  it('updates current project dynamically', () => {
    const mockProject: Project = {
      id: 'p1',
      name: 'HARU Repo',
      path: '/path/to/haru',
      added_at: 1000,
      last_opened_at: 1000,
    };

    useHaruStore.getState().setCurrentProject(mockProject);
    expect(useHaruStore.getState().currentProject).toEqual(mockProject);
  });

  it('handles selected project state correctly', () => {
    const mockProject: Project = {
      id: 'p2',
      name: 'Secondary Repo',
      path: '/path/to/secondary',
      added_at: 2000,
      last_opened_at: 2000,
    };

    useHaruStore.getState().setSelectedProject(mockProject);
    expect(useHaruStore.getState().selectedProject).toEqual(mockProject);
  });
});
