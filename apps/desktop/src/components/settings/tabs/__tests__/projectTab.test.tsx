import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import ProjectTab from '../ProjectTab';
import { useStore } from '../../../../store';
import { useHaruStore } from '../../../../store/haruStore';

beforeEach(() => {
  cleanup();
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
  useStore.setState({ currentDir: 'C:/work/haru' });
  useHaruStore.setState({
    projects: [],
    currentProject: null,
    indexingStatus: 'idle',
    indexPhase: 'Idle',
    indexerDetail: null,
  });
});

afterEach(() => cleanup());

describe('ProjectTab', () => {
  it('renders without a selected project and tolerates an empty ignore payload', async () => {
    render(<ProjectTab />);

    expect(screen.getByText('Project & Session Settings')).toBeInTheDocument();
    expect(screen.getByText('C:/work/haru')).toBeInTheDocument();
    expect(screen.getByText('Code Indexer Status')).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByText(/loading ignore file/i)).toBeNull());
    expect(screen.getByPlaceholderText(/node_modules/)).toBeInTheDocument();
    expect(invokeMock).toHaveBeenCalledWith('get_index_ignore', { dir: 'C:/work/haru' });
  });
});
