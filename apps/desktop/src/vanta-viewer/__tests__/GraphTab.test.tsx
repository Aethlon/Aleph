import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import GraphTab from '../GraphTab';
import * as api from '../../lib/api/vantaViewer';

/**
 * The Graph tab is three reads over one snapshot and a selection shared between
 * them.
 *
 * Cytoscape is mocked out: the renderer is already covered by the IDE's own
 * `GraphView.test.tsx` against a recording core, and what is untested here is the
 * wiring — which commands run, that they run together, and that the entry point
 * the tab opens on is the same symbol the hot list ranks first.
 */

vi.mock('../DependencyGraph', () => ({
  default: ({ selected }: { selected: string | null }) => (
    <div data-testid="graph-canvas" data-selected={selected ?? ''} />
  ),
}));

const GRAPH: api.ViewerGraphJson = {
  nodes: [
    {
      id: 'a~1',
      label: 'a::serve',
      node_type: 'symbol',
      file: 'src\\a.rs',
      line: 10,
      metadata: { in_degree: 12, out_degree: 3 },
    },
    {
      id: 'a~2',
      label: 'a::parse',
      node_type: 'symbol',
      file: 'src\\a.rs',
      line: 40,
      metadata: { in_degree: 7, out_degree: 5 },
    },
  ],
  edges: [
    { source: 'a~1', target: 'a~2', kind: 'calls', weight: null, in_cycle: false },
    { source: 'a~2', target: 'a~1', kind: 'calls', weight: null, in_cycle: true },
  ],
  truncated: false,
};

const MATRIX: api.AdjacencyView = {
  axis: ['a::serve', 'a::parse'],
  axis_files: ['src\\a.rs', 'src\\a.rs'],
  rows: 2,
  cells: [{ row: 0, col: 1, weight: 2 }],
  max_weight: 2,
  total_symbols: 2,
  truncated: false,
};

const FILE_MATRIX: api.AdjacencyView = {
  axis: ['src\\a.rs', 'src\\b.rs'],
  axis_files: ['src\\a.rs', 'src\\b.rs'],
  rows: 2,
  cells: [{ row: 0, col: 1, weight: 4 }],
  max_weight: 4,
  total_symbols: 2,
  truncated: false,
};

const HOTSPOTS: api.HotspotView[] = [
  { id: 'a~1', label: 'a::serve', file: 'src\\a.rs', line: 10, kind: 'fn', in_degree: 12, out_degree: 3, in_cycle: true },
  { id: 'a~2', label: 'a::parse', file: 'src\\a.rs', line: 40, kind: 'fn', in_degree: 7, out_degree: 5, in_cycle: false },
];

beforeEach(() => {
  vi.restoreAllMocks();
  vi.spyOn(api, 'viewerSymbolGraph').mockResolvedValue(GRAPH);
  vi.spyOn(api, 'viewerAdjacency').mockResolvedValue(MATRIX);
  vi.spyOn(api, 'viewerFileAdjacency').mockResolvedValue(FILE_MATRIX);
  vi.spyOn(api, 'viewerHotspots').mockResolvedValue(HOTSPOTS);
});

describe('graph tab', () => {
  it('reads the graph, the file matrix, the symbol matrix and the hot list together', async () => {
    render(<GraphTab dir="C:/proj" />);
    await waitFor(() => expect(api.viewerSymbolGraph).toHaveBeenCalledWith('C:/proj'));
    // All four are projections of one cached snapshot, so a second read is nearly
    // free and switching panes costs nothing.
    expect(api.viewerAdjacency).toHaveBeenCalledWith('C:/proj');
    expect(api.viewerFileAdjacency).toHaveBeenCalledWith('C:/proj');
    expect(api.viewerHotspots).toHaveBeenCalledWith('C:/proj');
  });

  it('opens on the highest in-degree symbol, which is the one the hot list leads with', async () => {
    render(<GraphTab dir="C:/proj" />);
    await waitFor(() =>
      expect(screen.getByTestId('graph-canvas')).toHaveAttribute('data-selected', 'a~1'),
    );
  });

  it('says why there is no graph rather than showing an empty canvas', async () => {
    vi.mocked(api.viewerSymbolGraph).mockResolvedValue({
      nodes: [],
      edges: [],
      truncated: false,
    });
    vi.mocked(api.viewerHotspots).mockResolvedValue([]);
    render(<GraphTab dir="C:/proj" />);
    expect(await screen.findByText(/No dependency graph yet/i)).toBeInTheDocument();
  });

  it('surfaces a failed read', async () => {
    vi.mocked(api.viewerSymbolGraph).mockRejectedValue(new Error('store closed'));
    render(<GraphTab dir="C:/proj" />);
    expect(await screen.findByText('Error: store closed')).toBeInTheDocument();
  });

  it('counts nodes, edges and cycle edges', async () => {
    render(<GraphTab dir="C:/proj" />);
    await screen.findByTestId('graph-canvas');
    // Asserted on the whole stat, not a bare number: the count and its noun are
    // one fact and "2" alone says nothing about which one it was.
    expect(screen.getByTestId('stat-symbols')).toHaveTextContent('2 symbols');
    expect(screen.getByTestId('stat-edges')).toHaveTextContent('2 edges');
    expect(screen.getByText('1 in cycles')).toBeInTheDocument();
  });

  it('opens the matrix on files, because a change lands in files', async () => {
    const user = userEvent.setup();
    render(<GraphTab dir="C:/proj" />);
    await screen.findByTestId('graph-canvas');

    await user.click(screen.getByRole('button', { name: 'Adjacency matrix' }));
    expect(await screen.findByTestId('matrix-coverage')).toHaveTextContent('2 files');
  });

  it('switches the matrix to symbols for a precise pair question', async () => {
    const user = userEvent.setup();
    render(<GraphTab dir="C:/proj" />);
    await screen.findByTestId('graph-canvas');

    await user.click(screen.getByRole('button', { name: 'Adjacency matrix' }));
    await screen.findByTestId('matrix-coverage');
    await user.click(screen.getByRole('button', { name: 'By symbols' }));
    expect(await screen.findByTestId('matrix-coverage')).toHaveTextContent('2 symbols');
  });

  it('ranks the hot list by in-degree, which is the blast radius', async () => {
    const user = userEvent.setup();
    render(<GraphTab dir="C:/proj" />);
    await screen.findByTestId('graph-canvas');

    await user.click(screen.getByRole('button', { name: 'Hot files' }));
    const rows = await screen.findAllByText(/a::(serve|parse)/);
    expect(rows[0]).toHaveTextContent('a::serve');
  });

  it('marks a symbol that takes part in a cycle', async () => {
    const user = userEvent.setup();
    render(<GraphTab dir="C:/proj" />);
    await screen.findByTestId('graph-canvas');
    await user.click(screen.getByRole('button', { name: 'Hot files' }));
    expect(await screen.findByTitle(/does not terminate on its own/i)).toBeInTheDocument();
  });

  it('selects a hot symbol into the graph', async () => {
    const user = userEvent.setup();
    render(<GraphTab dir="C:/proj" />);
    await screen.findByTestId('graph-canvas');
    await user.click(screen.getByRole('button', { name: 'Hot files' }));
    await user.click(await screen.findByText('a::parse'));
    await user.click(screen.getByRole('button', { name: 'Dependency graph' }));
    expect(await screen.findByTestId('graph-canvas')).toHaveAttribute('data-selected', 'a~2');
  });

  it('names the selected symbol, its file and both degrees', async () => {
    render(<GraphTab dir="C:/proj" />);
    await screen.findByTestId('graph-canvas');
    expect(screen.getByText(/reached by 12/)).toHaveTextContent('depends on 3');
  });
});