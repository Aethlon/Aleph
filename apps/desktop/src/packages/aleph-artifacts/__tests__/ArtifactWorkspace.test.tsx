import { beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ArtifactDetail, ArtifactSummary, ArtifactVersion } from '../../../lib/api/artifacts';

const api = vi.hoisted(() => ({
  artifactList: vi.fn(),
  artifactGet: vi.fn(),
  artifactCreate: vi.fn(),
  artifactUpdate: vi.fn(),
  artifactPatch: vi.fn(),
  artifactLink: vi.fn(),
  artifactExport: vi.fn(),
  artifactRestore: vi.fn(),
  artifactVersions: vi.fn(),
  artifactDelete: vi.fn(),
  artifactExecute: vi.fn(),
}));

vi.mock('../../../lib/api/artifacts', () => api);

vi.mock('../../../components/ArtifactMarkdown', () => ({
  parseMarkdownForArtifact: (text: string) => <div data-testid="markdown-render">{text}</div>,
}));

import ArtifactWorkspace from '../ArtifactWorkspace';

const NOW = Date.now();

function summary(id: string, over: Partial<ArtifactSummary> = {}): ArtifactSummary {
  return {
    id,
    project_dir: 'C:/proj',
    session_id: null,
    agent_id: null,
    title: id,
    type: 'document',
    renderer: 'markdown',
    version: 1,
    created_at_ms: NOW - 10_000,
    updated_at_ms: NOW - 1_000,
    read_only: false,
    ...over,
  };
}

function detail(id: string, over: Partial<ArtifactDetail> = {}): ArtifactDetail {
  return {
    ...summary(id),
    source: '',
    state: {},
    dependencies: [],
    permissions: [],
    references: null,
    versions_count: 1,
    ...over,
  };
}

const SUMMARIES: ArtifactSummary[] = [
  summary('art-doc', { title: 'Release notes', type: 'document', renderer: 'markdown', version: 2 }),
  summary('art-canvas', { title: 'Flow board', type: 'canvas', renderer: 'svg-canvas' }),
  summary('art-viz', { title: 'Usage chart', type: 'visualization', renderer: 'chart' }),
  summary('art-proto', { title: 'Signup prototype', type: 'prototype', renderer: 'html' }),
  summary('art-diagram', { title: 'Schema map', type: 'excalidraw', renderer: 'excalidraw' }),
  summary('art-scene', { title: 'Sketch scene', type: 'excalidraw', renderer: 'excalidraw' }),
  summary('art-state', { title: 'State diagram', type: 'excalidraw', renderer: 'excalidraw' }),
  summary('legacy-board', {
    title: 'Legacy board',
    type: 'canvas',
    renderer: 'legacy',
    read_only: true,
    legacy_source: 'old-canvas.json',
  }),
];

const DETAILS: Record<string, ArtifactDetail> = {
  'art-doc': detail('art-doc', {
    title: 'Release notes',
    type: 'document',
    renderer: 'markdown',
    version: 2,
    source: '# Release notes\n\nBody text',
    state: {},
  }),
  'art-canvas': detail('art-canvas', {
    title: 'Flow board',
    type: 'canvas',
    renderer: 'svg-canvas',
    source: '',
    state: {
      nodes: [
        { id: 'n1', label: 'Start', x: 40, y: 40 },
        { id: 'n2', label: 'End', x: 260, y: 140 },
      ],
      edges: [{ id: 'e1', from: 'n1', to: 'n2' }],
    },
  }),
  'art-viz': detail('art-viz', {
    title: 'Usage chart',
    type: 'visualization',
    renderer: 'chart',
    source: '',
    state: {
      columns: ['month', 'value'],
      rows: [
        { month: 'Jan', value: 4 },
        { month: 'Feb', value: 9 },
      ],
    },
  }),
  'art-proto': detail('art-proto', {
    title: 'Signup prototype',
    type: 'prototype',
    renderer: 'html',
    source: '<!doctype html><html><body><p>Hello sandbox</p></body></html>',
    state: {},
  }),
  'art-diagram': detail('art-diagram', {
    title: 'Schema map',
    type: 'excalidraw',
    renderer: 'excalidraw',
    source: JSON.stringify({
      kind: 'database',
      title: 'Schema map',
      nodes: [
        { id: 'table:users', label: 'users', items: [{ label: 'id', meta: 'uuid', badges: ['PK'] }] },
        { id: 'table:posts', label: 'posts', items: [{ label: 'author_id', meta: 'uuid', badges: ['FK'] }] },
      ],
      edges: [{ from: 'table:posts', to: 'table:users', label: '1:N' }],
    }),
    state: {},
  }),
  'art-scene': detail('art-scene', {
    title: 'Sketch scene',
    type: 'excalidraw',
    renderer: 'excalidraw',
    source: JSON.stringify({
      type: 'excalidraw',
      version: 2,
      elements: [
        { id: 'a', type: 'rectangle', x: 0, y: 0, width: 120, height: 60 },
        { id: 'b', type: 'text', x: 10, y: 14, text: 'API', fontSize: 14 },
      ],
    }),
    state: {},
  }),
  'art-state': detail('art-state', {
    title: 'State diagram',
    type: 'excalidraw',
    renderer: 'excalidraw',
    source: '',
    state: {
      nodes: [{ id: 'api', label: 'API' }],
      edges: [],
    },
  }),
  'legacy-board': detail('legacy-board', {
    title: 'Legacy board',
    type: 'canvas',
    renderer: 'legacy',
    read_only: true,
    legacy_source: 'old-canvas.json',
    source: '{"nodes":[]}',
    state: { nodes: [], edges: [] },
  }),
};

const VERSIONS: ArtifactVersion[] = [
  {
    id: 'v1',
    artifact_id: 'art-doc',
    version: 1,
    title: 'Release notes',
    type: 'document',
    renderer: 'markdown',
    source: 'old',
    state: {},
    dependencies: [],
    permissions: [],
    references: null,
    created_at_ms: NOW - 5000,
  },
  {
    id: 'v2',
    artifact_id: 'art-doc',
    version: 2,
    title: 'Release notes',
    type: 'document',
    renderer: 'markdown',
    source: 'new',
    state: {},
    dependencies: [],
    permissions: [],
    references: null,
    created_at_ms: NOW - 1000,
  },
];

beforeEach(() => {
  cleanup();
  vi.clearAllMocks();
  api.artifactList.mockResolvedValue(SUMMARIES);
  api.artifactGet.mockImplementation((id: string) => Promise.resolve(DETAILS[id] ?? DETAILS['art-doc']));
  api.artifactCreate.mockResolvedValue(null);
  api.artifactUpdate.mockResolvedValue(null);
  api.artifactPatch.mockResolvedValue(null);
  api.artifactLink.mockResolvedValue(null);
  api.artifactExport.mockResolvedValue('{"id":"art-doc"}');
  api.artifactRestore.mockResolvedValue(null);
  api.artifactVersions.mockResolvedValue(VERSIONS);
  api.artifactDelete.mockResolvedValue(null);
  api.artifactExecute.mockResolvedValue(null);
});

describe('ArtifactWorkspace registry', () => {
  it('lists artifacts, filters by search and type, and marks legacy read-only', async () => {
    const user = userEvent.setup();
    render(<ArtifactWorkspace projectDir="C:/proj" />);

    expect(await screen.findByText('Release notes')).toBeInTheDocument();
    expect(api.artifactList).toHaveBeenCalledWith({ dir: 'C:/proj' });
    expect(screen.getByText('Flow board')).toBeInTheDocument();
    expect(screen.getAllByText('Read-only').length).toBeGreaterThan(0);

    const search = screen.getByRole('searchbox', { name: 'Search artifacts' });
    await user.type(search, 'Flow');
    expect(screen.getByText('Flow board')).toBeInTheDocument();
    expect(screen.queryByText('Release notes')).toBeNull();

    await user.clear(search);
    await user.click(screen.getByRole('button', { name: 'Canvas' }));
    expect(screen.getByText('Flow board')).toBeInTheDocument();
    expect(screen.getByText('Legacy board')).toBeInTheDocument();
    expect(screen.queryByText('Release notes')).toBeNull();
  });

  it('lists all artifacts when no project is open', async () => {
    render(<ArtifactWorkspace projectDir={null} />);
    expect(await screen.findByText('Release notes')).toBeInTheDocument();
    expect(api.artifactList).toHaveBeenCalledWith({ dir: undefined });
    expect(screen.queryByRole('combobox', { name: 'Project scope' })).toBeNull();
  });

  it('creates a new artifact with title, type, renderer, mode and starter state', async () => {
    const user = userEvent.setup();
    const created = detail('art-new', {
      title: 'Sprint plan',
      type: 'canvas',
      renderer: 'svg-canvas',
      version: 1,
      state: { nodes: [], edges: [] },
    });
    api.artifactCreate.mockResolvedValue(created);
    api.artifactGet.mockImplementation((id: string) =>
      Promise.resolve(id === 'art-new' ? created : DETAILS[id] ?? DETAILS['art-doc']),
    );
    render(<ArtifactWorkspace projectDir="C:/proj" />);
    await screen.findByText('Release notes');

    await user.click(screen.getByRole('button', { name: 'New artifact' }));
    const dialog = await screen.findByRole('dialog', { name: 'New artifact' });

    const title = within(dialog).getByLabelText('Artifact title');
    await user.clear(title);
    await user.type(title, 'Sprint plan');
    await user.selectOptions(within(dialog).getByLabelText('Artifact type'), 'canvas');
    expect(within(dialog).getByLabelText('Artifact renderer')).toHaveValue('svg-canvas');
    await user.click(within(dialog).getByLabelText('Programmable'));
    await user.click(within(dialog).getByRole('button', { name: 'Create artifact' }));

    await waitFor(() => expect(api.artifactCreate).toHaveBeenCalledTimes(1));
    expect(api.artifactCreate).toHaveBeenCalledWith(
      expect.objectContaining({
        title: 'Sprint plan',
        type: 'canvas',
        renderer: 'svg-canvas',
        mode: 'programmable',
        project_dir: 'C:/proj',
      }),
    );
    await waitFor(() => expect(api.artifactGet).toHaveBeenCalledWith('art-new'));
    expect(await screen.findByDisplayValue('Sprint plan')).toBeInTheDocument();
  });
});

describe('ArtifactWorkspace renderers', () => {
  it('switches between document, canvas, visualization and sandboxed prototype surfaces', async () => {
    const user = userEvent.setup();
    render(<ArtifactWorkspace projectDir="C:/proj" />);
    await screen.findByText('Release notes');

    await user.click(screen.getByRole('button', { name: /Release notes/ }));
    expect(await screen.findByTestId('markdown-render')).toHaveTextContent('# Release notes');
    expect(screen.getByRole('button', { name: 'Rendered' })).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByRole('button', { name: 'Code' }));
    expect(screen.getByLabelText('Document source editor')).toHaveValue('# Release notes\n\nBody text');
    await user.click(screen.getByRole('button', { name: 'Rendered' }));
    expect(screen.getByTestId('markdown-render')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Back to artifacts' }));
    await user.click(await screen.findByRole('button', { name: /Flow board/ }));
    expect(await screen.findByRole('img', { name: 'Interactive canvas diagram' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Add node' })).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Back to artifacts' }));
    await user.click(await screen.findByRole('button', { name: /Usage chart/ }));
    const table = await screen.findByRole('table');
    expect(screen.getByRole('searchbox', { name: 'Filter rows' })).toBeInTheDocument();
    expect(within(table).getByText('Jan')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Back to artifacts' }));
    await user.click(await screen.findByRole('button', { name: /Signup prototype/ }));
    const iframe = await screen.findByTestId('artifact-sandbox-iframe');
    expect(iframe).toHaveAttribute('sandbox', 'allow-scripts');
    expect(iframe.getAttribute('sandbox')).not.toContain('allow-same-origin');
    expect(iframe).toHaveAttribute('title', 'Artifact sandboxed preview');
    expect(screen.getByRole('button', { name: 'Refresh preview' })).toBeInTheDocument();
  });

  it('renders a saved excalidraw artifact from its card document and raw scene', async () => {
    const user = userEvent.setup();
    render(<ArtifactWorkspace projectDir="C:/proj" />);
    await screen.findByText('Schema map');

    await user.click(screen.getByRole('button', { name: /Schema map/ }));
    const card = await screen.findByRole('figure', { name: 'Schema map' });
    expect(card).toHaveClass('excalidraw-view');
    expect(card.querySelector('.ex-role-card')).not.toBeNull();
    expect(card.querySelector('.ex-role-edge')).not.toBeNull();

    await user.click(screen.getByRole('button', { name: 'Back to artifacts' }));
    await user.click(await screen.findByRole('button', { name: /Sketch scene/ }));
    const scene = await screen.findByRole('figure', { name: 'Sketch scene' });
    expect(scene).toHaveClass('excalidraw-view');
    expect(scene.querySelectorAll('.ex-element').length).toBeGreaterThanOrEqual(2);

    // Older diagrams saved the scene in `state` with an empty source.
    await user.click(screen.getByRole('button', { name: 'Back to artifacts' }));
    await user.click(await screen.findByRole('button', { name: /State diagram/ }));
    const fromState = await screen.findByRole('figure', { name: 'State diagram' });
    expect(fromState).toHaveClass('excalidraw-view');
    expect(fromState.querySelector('.ex-role-card')).not.toBeNull();
  });

  it('shows versions and restores a previous version', async () => {
    const user = userEvent.setup();
    render(<ArtifactWorkspace projectDir="C:/proj" />);
    await screen.findByText('Release notes');
    await user.click(screen.getByRole('button', { name: /Release notes/ }));
    await screen.findByTestId('markdown-render');

    await user.click(screen.getByRole('button', { name: 'Versions' }));
    expect(await screen.findByText('Version timeline')).toBeInTheDocument();
    const timeline = screen.getByLabelText('Artifact versions');
    expect(within(timeline).getByText('v2')).toBeInTheDocument();
    expect(within(timeline).getByText('v1')).toBeInTheDocument();

    const getCallsBefore = api.artifactGet.mock.calls.length;
    await user.click(screen.getByRole('button', { name: 'Restore v1' }));
    await waitFor(() => expect(api.artifactRestore).toHaveBeenCalledWith('art-doc', 1));
    await waitFor(() =>
      expect(api.artifactGet.mock.calls.length).toBeGreaterThan(getCallsBefore),
    );
  });

  it('hides edit, delete and restore actions for read-only legacy artifacts', async () => {
    const user = userEvent.setup();
    const { container } = render(<ArtifactWorkspace projectDir="C:/proj" />);
    await screen.findByText('Legacy board');
    await user.click(screen.getByRole('button', { name: /Legacy board/ }));
    await waitFor(() => expect(container.querySelector('.haru-artifact-header')).not.toBeNull());
    expect(screen.getAllByText('Read-only').length).toBeGreaterThan(0);

    const header = container.querySelector('.haru-artifact-header') as HTMLElement;
    expect(within(header).queryByRole('button', { name: /^Save/ })).toBeNull();
    expect(within(header).queryByRole('button', { name: /^Delete/ })).toBeNull();
    expect(within(header).getByRole('button', { name: /Patch \/ Inspect/ })).toBeInTheDocument();

    await user.click(within(header).getByRole('button', { name: /Patch \/ Inspect/ }));
    expect(await screen.findByText('Inspector')).toBeInTheDocument();
    expect(screen.queryByLabelText('Patch JSON')).toBeNull();

    await user.click(within(header).getByRole('button', { name: 'Versions' }));
    expect(await screen.findByText('Version timeline')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Restore/ })).toBeNull();
  });
});
