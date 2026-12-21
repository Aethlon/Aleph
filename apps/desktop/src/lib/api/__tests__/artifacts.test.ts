import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  artifactCreate,
  artifactDelete,
  artifactExecute,
  artifactExport,
  artifactGet,
  artifactLink,
  artifactList,
  artifactPatch,
  artifactRestore,
  artifactUpdate,
  artifactVersions,
} from '../artifacts';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

const SUMMARY = {
  id: 'art-1',
  project_dir: 'C:/proj',
  session_id: 's-1',
  agent_id: null,
  title: 'Release notes',
  type: 'document',
  renderer: 'markdown',
  version: 2,
  created_at_ms: 1000,
  updated_at_ms: 2000,
  read_only: false,
};

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('artifacts api', () => {
  it('lists with camelCase filter args and normalises legacy read-only records', async () => {
    invokeMock.mockResolvedValue([
      SUMMARY,
      {
        ...SUMMARY,
        id: 'legacy-old',
        title: 'Old board',
        read_only: false,
        legacy_source: 'canvas.json',
      },
    ]);
    const list = await artifactList({ dir: 'C:/proj', typeFilter: 'canvas', renderer: 'svg', query: 'old' });
    expect(invokeMock).toHaveBeenCalledWith('artifact_list', {
      dir: 'C:/proj',
      typeFilter: 'canvas',
      renderer: 'svg',
      query: 'old',
    });
    expect(list[0]).toMatchObject({ id: 'art-1', project_dir: 'C:/proj', updated_at_ms: 2000, read_only: false });
    expect(list[1]).toMatchObject({ id: 'legacy-old', read_only: true, legacy_source: 'canvas.json' });
  });

  it('lists all artifacts when no dir is given', async () => {
    invokeMock.mockResolvedValue([]);
    await artifactList();
    expect(invokeMock).toHaveBeenCalledWith('artifact_list', {
      dir: undefined,
      typeFilter: undefined,
      renderer: undefined,
      query: undefined,
    });
  });

  it('gets and adapts detail fields including state, dependencies, permissions and references', async () => {
    invokeMock.mockResolvedValue({
      ...SUMMARY,
      source: '# Hello',
      state: { cells: [] },
      dependencies: ['art-2'],
      permissions: ['read'],
      references: { origin: 'agent' },
      versions_count: 3,
    });
    const detail = await artifactGet('art-1');
    expect(invokeMock).toHaveBeenCalledWith('artifact_get', { id: 'art-1' });
    expect(detail).toMatchObject({
      id: 'art-1',
      source: '# Hello',
      state: { cells: [] },
      dependencies: ['art-2'],
      permissions: ['read'],
      references: { origin: 'agent' },
      versions_count: 3,
    });
  });

  it('creates, updates and patches with camelCase command args', async () => {
    invokeMock.mockResolvedValue({ ...SUMMARY, id: 'art-new' });
    await artifactCreate({ title: 'New', type: 'canvas', renderer: 'svg-canvas', mode: 'instant', source: '', state: {} });
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_create', {
      input: { title: 'New', type: 'canvas', renderer: 'svg-canvas', mode: 'instant', source: '', state: {} },
    });

    await artifactUpdate('art-new', { title: 'Renamed', source: 'x' });
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_update', {
      id: 'art-new',
      patch: { title: 'Renamed', source: 'x' },
    });

    await artifactPatch('art-new', { state: { nodes: [], edges: [] } });
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_patch', {
      id: 'art-new',
      patch: { state: { nodes: [], edges: [] } },
    });
  });

  it('links, exports, restores, lists versions, deletes and executes', async () => {
    invokeMock.mockResolvedValueOnce(null);
    await artifactLink('from-1', 'to-2', 'depends-on');
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_link', {
      fromId: 'from-1',
      toId: 'to-2',
      relation: 'depends-on',
    });

    invokeMock.mockResolvedValueOnce('{"id":"art-1"}');
    await expect(artifactExport('art-1')).resolves.toBe('{"id":"art-1"}');
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_export', { id: 'art-1' });

    invokeMock.mockResolvedValueOnce(null);
    await artifactRestore('art-1', 1);
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_restore', { id: 'art-1', version: 1 });

    invokeMock.mockResolvedValueOnce([
      {
        id: 'v1',
        artifact_id: 'art-1',
        version: 1,
        title: 'Release notes',
        type: 'document',
        renderer: 'markdown',
        source: 'old',
        state: {},
        dependencies: [],
        permissions: [],
        references: null,
        created_at_ms: 900,
      },
    ]);
    const versions = await artifactVersions('art-1');
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_versions', { id: 'art-1' });
    expect(versions[0]).toMatchObject({ id: 'v1', artifact_id: 'art-1', version: 1, source: 'old' });

    invokeMock.mockResolvedValueOnce(null);
    await artifactDelete('art-1');
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_delete', { id: 'art-1' });

    invokeMock.mockResolvedValueOnce({
      mode: 'sandbox',
      artifact_id: 'art-1',
      renderer: 'html',
      type: 'prototype',
      source: '<p>x</p>',
      state: {},
      permissions: [],
      input: { run: true },
    });
    const execution = await artifactExecute('art-1', { run: true });
    expect(invokeMock).toHaveBeenLastCalledWith('artifact_execute', {
      id: 'art-1',
      input: { run: true },
    });
    expect(execution).toMatchObject({
      mode: 'sandbox',
      artifact_id: 'art-1',
      renderer: 'html',
      type: 'prototype',
      source: '<p>x</p>',
      input: { run: true },
    });
  });
});
