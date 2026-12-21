import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { render, screen, waitFor, act } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import App from '../App';
import * as api from '../../lib/api/vantaViewer';
import * as vantaApi from '../../lib/api/vanta';
import * as knowledgeApi from '../../lib/api/vantaKnowledge';
import * as win from '../../lib/windowVantaViewer';

/**
 * The inspector shell's only job is picking which project is shown and which tab
 * is visible. These tests pin the two ways that can go wrong and go silently:
 * the project it opens with (URL parameter vs registry vs the cross-window
 * event) and the fact that a tab renders at all.
 */

const listeners: Record<string, Array<(event: { payload: unknown }) => void>> = {};

function fire(event: string, payload: unknown): void {
  for (const cb of listeners[event] ?? []) cb({ payload });
}

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((event: string, cb: (e: { payload: unknown }) => void) => {
    (listeners[event] ??= []).push(cb);
    return Promise.resolve(() => {
      listeners[event] = (listeners[event] ?? []).filter((f) => f !== cb);
    });
  }),
  emit: vi.fn().mockResolvedValue(undefined),
  emitTo: vi.fn().mockResolvedValue(undefined),
}));

vi.mock('../../lib/windowVantaViewer', async () => {
  const actual = await vi.importActual<typeof import('../../lib/windowVantaViewer')>(
    '../../lib/windowVantaViewer',
  );
  return {
    ...actual,
    markVantaViewerReady: vi.fn(),
  };
});

// Cytoscape needs a canvas jsdom does not have, and this file is about the shell
// picking a project and a tab. The renderer's own mapping is covered by
// `GraphView.test.tsx` in the IDE and by `GraphTab.test.tsx` here.
vi.mock('../DependencyGraph', () => ({
  default: () => <div data-testid="dependency-graph-canvas" />,
}));

function setSearch(search: string): void {
  Object.defineProperty(window, 'location', {
    value: { search },
    writable: true,
    configurable: true,
  });
}

const FINGERPRINTS: api.FileFingerprintView[] = [{ path: 'src\\a.rs', content_hash: 7 }];

beforeEach(() => {
  for (const key of Object.keys(listeners)) delete listeners[key];
  setSearch('');
  vi.restoreAllMocks();
  vi.mocked(win.markVantaViewerReady).mockClear();
  vi.spyOn(api, 'viewerProjects').mockResolvedValue([]);
  vi.spyOn(api, 'viewerFingerprints').mockResolvedValue(FINGERPRINTS);
  vi.spyOn(api, 'viewerMerkle').mockResolvedValue({
    root_hash: 1,
    file_count: 1,
    directory_count: 1,
    root: { hash: 1, kind: 'directory', path: '', files: 1, children: [] },
  });
  vi.spyOn(api, 'viewerSymbolEdges').mockResolvedValue({
    found: true,
    symbol: '1',
    qualified_name: 'a::serve',
    kind: 'fn',
    file: 'src\\a.rs',
    out: [],
    inbound: [],
  });
  vi.spyOn(api, 'viewerFile').mockResolvedValue({
    path: 'src\\a.rs',
    known: true,
    file_id: 'f1',
    symbols: [],
  });
  vi.spyOn(api, 'viewerHotspots').mockResolvedValue([]);
  vi.spyOn(api, 'viewerSymbolGraph').mockResolvedValue({
    nodes: [],
    edges: [],
    truncated: false,
  });
  vi.spyOn(api, 'viewerAdjacency').mockResolvedValue({
    axis: [],
    axis_files: [],
    rows: 0,
    cells: [],
    max_weight: 1,
    total_symbols: 0,
    truncated: false,
  });
  vi.spyOn(api, 'viewerFileAdjacency').mockResolvedValue({
    axis: [],
    axis_files: [],
    rows: 0,
    cells: [],
    max_weight: 1,
    total_symbols: 0,
    truncated: false,
  });
  vi.spyOn(api, 'viewerBlast').mockResolvedValue({
    seeds: [],
    files: [],
    caveats: [],
    symbol_total: 0,
    file_total: 0,
    truncated: false,
    depth_reached: 0,
    class: 'interface',
    channels: ['callers'],
  });
  vi.spyOn(api, 'memoryApiGraphExpand').mockResolvedValue({
    nodes: [],
    edges: [],
    truncated: false,
  });
  vi.spyOn(vantaApi, 'vantaWorldState').mockResolvedValue(null);
  vi.spyOn(knowledgeApi, 'vantaMemoryRecall').mockResolvedValue([]);
  vi.spyOn(knowledgeApi, 'vantaMemoryTree').mockResolvedValue([]);
  vi.spyOn(knowledgeApi, 'vantaNotesList').mockResolvedValue([]);
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('VANTA inspector shell', () => {
  it('falls back to the registry when no ?dir= was passed', async () => {
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha', 'C:\\proj\\beta']);
    render(<App />);
    // No project selected until the poll resolves, then the first open one.
    await waitFor(() => expect(screen.getByDisplayValue('alpha')).toBeInTheDocument());
    expect(screen.getByDisplayValue('alpha')).toBeInTheDocument();
  });

  it('opens on the project named by ?dir=, ahead of the registry', async () => {
    setSearch('?dir=C%3A%5Cproj%5Cbeta');
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha', 'C:\\proj\\beta']);
    render(<App />);
    await waitFor(() => expect(screen.getByDisplayValue('beta')).toBeInTheDocument());
  });

  it('drops a ?dir= that no longer names an open project', async () => {
    setSearch('?dir=C%3A%5Cproj%5Cgone');
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha']);
    render(<App />);
    await waitFor(() => expect(screen.getByDisplayValue('alpha')).toBeInTheDocument());
    expect(screen.queryByDisplayValue('gone')).not.toBeInTheDocument();
  });

  it('follows the main window when it hands over a project', async () => {
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha', 'C:\\proj\\beta']);
    render(<App />);
    await waitFor(() => expect(screen.getByDisplayValue('alpha')).toBeInTheDocument());

    await act(async () => {
      fire('vanta-viewer:project', 'C:\\proj\\beta');
    });
    expect(screen.getByDisplayValue('beta')).toBeInTheDocument();
  });

  it('announces readiness so an early project send is queued, not dropped', async () => {
    render(<App />);
    await waitFor(() => expect(win.markVantaViewerReady).toHaveBeenCalled());
  });

  it('says so plainly when no project is open, instead of showing an empty table', async () => {
    vi.mocked(api.viewerProjects).mockResolvedValue([]);
    render(<App />);
    expect(await screen.findByText(/No project is open/i)).toBeInTheDocument();
  });

  it('surfaces a registry failure rather than rendering as if there were no projects', async () => {
    vi.mocked(api.viewerProjects).mockRejectedValue(new Error('registry exploded'));
    render(<App />);
    expect(await screen.findByText('registry exploded')).toBeInTheDocument();
  });

  it('renders each tab with its own reader', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha']);
    render(<App />);
    await waitFor(() => expect(screen.getByDisplayValue('alpha')).toBeInTheDocument());

    // Index is the default and reads fingerprints.
    await waitFor(() => expect(api.viewerFingerprints).toHaveBeenCalledWith('C:\\proj\\alpha'));

    await user.click(screen.getByRole('button', { name: /Merkle/i }));
    await waitFor(() => expect(api.viewerMerkle).toHaveBeenCalledWith('C:\\proj\\alpha'));

    await user.click(screen.getByRole('button', { name: /Graph/i }));
    await user.click(screen.getByRole('button', { name: /Impact/i }));
    expect(screen.getByPlaceholderText(/symbol you are about to change/i)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /Dependencies/i }));
    expect(screen.getByPlaceholderText(/qualified name or an entity id/i)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /World/i }));
    await waitFor(() => expect(vantaApi.vantaWorldState).toHaveBeenCalledWith('C:\\proj\\alpha'));

    await user.click(screen.getByRole('button', { name: /Knowledge/i }));
    await waitFor(() =>
      expect(knowledgeApi.vantaMemoryRecall).toHaveBeenCalledWith(
        'C:\\proj\\alpha',
        undefined,
        undefined,
        'repo',
        50,
      ),
    );
  });

  it('offers the load-bearing symbols as one-click traces, not just a search box', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha']);
    vi.mocked(api.viewerHotspots).mockResolvedValue([
      { id: '1', label: 'a::serve', file: 'src\\a.rs', line: 1, kind: 'fn', in_degree: 9, out_degree: 2, in_cycle: false },
    ]);
    render(<App />);
    await waitFor(() => expect(screen.getByDisplayValue('alpha')).toBeInTheDocument());

    await user.click(screen.getByRole('button', { name: /Dependencies/i }));
    await user.click(await screen.findByRole('button', { name: 'a::serve' }));

    await waitFor(() =>
      expect(api.viewerSymbolEdges).toHaveBeenCalledWith('C:\\proj\\alpha', 'a::serve'),
    );
  });

  it('traces a symbol from the Dependencies tab', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha']);
    render(<App />);
    await waitFor(() => expect(screen.getByDisplayValue('alpha')).toBeInTheDocument());

    await user.click(screen.getByRole('button', { name: /Dependencies/i }));
    await user.type(screen.getByPlaceholderText(/qualified name or an entity id/i), 'a::serve');
    await user.click(screen.getByRole('button', { name: /Trace/i }));

    await waitFor(() =>
      expect(api.viewerSymbolEdges).toHaveBeenCalledWith('C:\\proj\\alpha', 'a::serve'),
    );
    expect(await screen.findByText('a::serve')).toBeInTheDocument();
  });

  it('reports an unresolvable symbol as missing, not as an empty graph', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerSymbolEdges).mockResolvedValue({
      found: false,
      symbol: 'nope',
      qualified_name: '',
      kind: '',
      file: null,
      out: [],
      inbound: [],
    });
    vi.mocked(api.viewerProjects).mockResolvedValue(['C:\\proj\\alpha']);
    render(<App />);
    await waitFor(() => expect(screen.getByDisplayValue('alpha')).toBeInTheDocument());

    await user.click(screen.getByRole('button', { name: /Dependencies/i }));
    await user.type(screen.getByPlaceholderText(/qualified name or an entity id/i), 'nope');
    await user.click(screen.getByRole('button', { name: /Trace/i }));

    expect(await screen.findByText(/No such symbol/i)).toBeInTheDocument();
  });
});