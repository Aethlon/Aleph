/**
 * The Graph panel's own wiring, not the canvas.
 *
 * Two failures this file exists to prevent:
 *
 * * A bootstrap failure used to be cleared by the first successful notes read,
 *   so "no vanta service for <project>" disappeared and the canvas sat empty.
 * * The agent window never initialises `haruStore`'s indexing listeners, so the
 *   graph stage's completion never reached this panel. It listens for
 *   `indexing-stage` itself; that transition is what reloads the canvas.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const listenMock = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/event', () => ({ listen: listenMock }));

const graphMounts = vi.hoisted(() => ({ count: 0 }));
vi.mock('../../../features/memory/GraphView', () => ({
  default: () => {
    graphMounts.count += 1;
    return <div data-testid="graph-view" />;
  },
}));

vi.mock('../../../lib/api/graphNotes', () => ({
  graphNotesApi: {
    list: vi.fn(async () => []),
    add: vi.fn(),
    setStatus: vi.fn(),
    remove: vi.fn(),
  },
}));

import GraphPanel from '../GraphPanel';

type StageHandler = (event: { payload: { dir: string; stage: string; status: string; detail?: string | null } }) => void;

let stageHandler: StageHandler | null = null;

beforeEach(() => {
  stageHandler = null;
  graphMounts.count = 0;
  invokeMock.mockReset();
  listenMock.mockReset();
  listenMock.mockImplementation(async (event: string, handler: StageHandler) => {
    if (event === 'indexing-stage') stageHandler = handler;
    return () => undefined;
  });
});

describe('GraphPanel bootstrap', () => {
  it('keeps a bootstrap failure visible after the notes read succeeds', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'vanta_bootstrap') throw new Error('no vanta service for C:/proj');
      if (cmd === 'graph_notes_list') return [];
      return null;
    });

    render(<GraphPanel dir="C:/proj" />);

    expect(await screen.findByText(/Graph index unavailable/)).toBeInTheDocument();
    expect(screen.getByText(/no vanta service/)).toBeInTheDocument();

    // The notes request resolves first in production; wait a macrotask so its
    // `setNotes` has run, then assert it did not wipe the bootstrap error.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(screen.getByText(/Graph index unavailable/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument();
  });
});

describe('GraphPanel indexing stages', () => {
  it('shows the graph build and reloads the canvas when the stage completes', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'vanta_bootstrap') return {};
      if (cmd === 'graph_notes_list') return [];
      return null;
    });

    render(<GraphPanel dir="C:/proj" />);
    await waitFor(() => expect(graphMounts.count).toBeGreaterThanOrEqual(2));
    await waitFor(() => expect(stageHandler).not.toBeNull());
    const before = graphMounts.count;

    await act(async () => {
      stageHandler?.({
        payload: { dir: 'c:/proj/', stage: 'graph', status: 'running', detail: 'building communities' },
      });
    });
    expect(await screen.findByText(/building communities for C:\/proj/)).toBeInTheDocument();

    await act(async () => {
      stageHandler?.({ payload: { dir: 'c:/proj', stage: 'graph', status: 'complete', detail: null } });
    });
    await waitFor(() => expect(graphMounts.count).toBeGreaterThan(before));
    expect(screen.queryByText(/building communities for C:\/proj/)).not.toBeInTheDocument();
  });

  it('ignores a stage event for another project', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'vanta_bootstrap') return {};
      if (cmd === 'graph_notes_list') return [];
      return null;
    });

    render(<GraphPanel dir="C:/proj" />);
    await waitFor(() => expect(graphMounts.count).toBeGreaterThanOrEqual(2));
    const before = graphMounts.count;

    await act(async () => {
      stageHandler?.({ payload: { dir: 'C:/other', stage: 'graph', status: 'complete', detail: null } });
    });
    expect(graphMounts.count).toBe(before);
  });
});
