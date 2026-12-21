import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const listDirectory = vi.fn();
const readFile = vi.fn();
const viewerKind = vi.fn();
const fsDeletePath = vi.fn();
const fsExists = vi.fn();

vi.mock('../../lib/api/files', () => ({
  listDirectory: (...a: unknown[]) => listDirectory(...a),
  readFile: (...a: unknown[]) => readFile(...a),
  viewerKind: (...a: unknown[]) => viewerKind(...a),
  fsDeletePath: (...a: unknown[]) => fsDeletePath(...a),
  fsExists: (...a: unknown[]) => fsExists(...a),
  sandboxRoot: () => 'C:/proj',
}));

const { useArtifactStore, findArtifact } = await import('../artifactStore');

const DIR = 'C:/proj';
const ARTIFACTS = 'C:/proj/.haru/artifacts';

const node = (name: string, dir = `${ARTIFACTS}/`): { name: string; absolute_path: string; is_dir: boolean; children?: never[] } => ({
  name,
  absolute_path: dir + name,
  is_dir: false,
});

function listing(names: string[]) {
  return { epoch: 1, nodes: names.map((n) => node(n)) };
}

beforeEach(() => {
  localStorage.clear();
  listDirectory.mockReset();
  readFile.mockReset();
  viewerKind.mockReset();
  fsDeletePath.mockReset();
  useArtifactStore.setState({
    artifacts: [],
    projectKey: null,
    status: 'idle',
    error: null,
    previewArtifact: null,
    previewContent: null,
    previewLoading: false,
  });
});

afterEach(() => {
  localStorage.clear();
});

describe('loadArtifacts', () => {
  it('lists the project artifact directory', async () => {
    listDirectory.mockResolvedValue(listing(['plan-refactor-1712.md']));
    viewerKind.mockResolvedValue({ kind: 'text', size: 2048 });

    await useArtifactStore.getState().loadArtifacts(DIR);

    expect(listDirectory).toHaveBeenCalledWith(ARTIFACTS, [], 0);
    const { artifacts, status } = useArtifactStore.getState();
    expect(status).toBe('ready');
    expect(artifacts).toHaveLength(1);
    expect(artifacts[0]).toMatchObject({
      path: `${ARTIFACTS}/plan-refactor-1712.md`,
      title: 'plan refactor 1712',
      type: 'plan',
      size: 2048,
    });
  });

  it('falls back to .haru/ when artifacts/ does not exist yet', async () => {
    listDirectory.mockImplementation(async (path: string) => {
      if (path.endsWith('artifacts')) throw new Error('not found');
      return listing(['design-adr-1.md']);
    });
    viewerKind.mockResolvedValue({ kind: 'text' });

    await useArtifactStore.getState().loadArtifacts(DIR);

    expect(listDirectory).toHaveBeenNthCalledWith(1, ARTIFACTS, [], 0);
    expect(listDirectory).toHaveBeenNthCalledWith(2, 'C:/proj/.haru', [], 0);
    expect(useArtifactStore.getState().artifacts[0].type).toBe('design');
  });

  it('ignores non-markdown files and dotfiles', async () => {
    listDirectory.mockResolvedValue({
      epoch: 1,
      nodes: [...['a.md', 'b.json', 'c.png', '.hidden.md'].map((n) => node(n)) as never[], { name: 'sub', absolute_path: `${ARTIFACTS}/sub`, is_dir: true }],
    });
    viewerKind.mockResolvedValue({ kind: 'text' });

    await useArtifactStore.getState().loadArtifacts(DIR);

    expect(useArtifactStore.getState().artifacts.map((a) => a.title)).toEqual(['a']);
  });

  it('still lists an artifact when viewer_kind fails', async () => {
    listDirectory.mockResolvedValue(listing(['plan.md']));
    viewerKind.mockRejectedValue(new Error('out of scope'));

    await useArtifactStore.getState().loadArtifacts(DIR);

    expect(useArtifactStore.getState().status).toBe('ready');
    expect(useArtifactStore.getState().artifacts).toHaveLength(1);
  });

  it('reports an error when neither directory can be listed', async () => {
    listDirectory.mockRejectedValue(new Error('Permission denied'));
    await useArtifactStore.getState().loadArtifacts(DIR);
    expect(useArtifactStore.getState().status).toBe('error');
    expect(useArtifactStore.getState().error).toContain('Permission denied');
  });

  it('clears everything for an empty project dir', async () => {
    await useArtifactStore.getState().loadArtifacts('');
    expect(listDirectory).not.toHaveBeenCalled();
    expect(useArtifactStore.getState()).toMatchObject({ artifacts: [], projectKey: null, status: 'idle' });
  });

  it('does not re-list the same project twice', async () => {
    listDirectory.mockResolvedValue(listing(['plan.md']));
    viewerKind.mockResolvedValue({ kind: 'text' });

    await useArtifactStore.getState().loadArtifacts(DIR);
    await useArtifactStore.getState().loadArtifacts(DIR);

    expect(listDirectory).toHaveBeenCalledTimes(1);
  });

  it('re-lists when the project changes', async () => {
    listDirectory.mockResolvedValue(listing(['plan.md']));
    viewerKind.mockResolvedValue({ kind: 'text' });

    await useArtifactStore.getState().loadArtifacts(DIR);
    await useArtifactStore.getState().loadArtifacts('C:/other');

    expect(listDirectory).toHaveBeenCalledTimes(2);
    expect(useArtifactStore.getState().projectKey).toBe('C:/other');
  });

  it('drops a response that arrives after the project changed', async () => {
    let release: (v: unknown) => void = () => {};
    listDirectory.mockImplementationOnce(
      () => new Promise((resolve) => { release = resolve as (v: unknown) => void; }) as Promise<never>,
    );
    viewerKind.mockResolvedValue({ kind: 'text' });

    const slow = useArtifactStore.getState().loadArtifacts(DIR);
    await useArtifactStore.getState().loadArtifacts('C:/other');
    release(listing(['stale.md']));
    await slow;

    expect(useArtifactStore.getState().projectKey).toBe('C:/other');
    expect(useArtifactStore.getState().artifacts.map((a) => a.title)).not.toContain('stale');
  });
});

describe('persistence', () => {
  it('restores the list per project after a reload', async () => {
    listDirectory.mockResolvedValue(listing(['plan.md']));
    viewerKind.mockResolvedValue({ kind: 'text' });
    await useArtifactStore.getState().loadArtifacts(DIR);

    const stored = JSON.parse(localStorage.getItem('haru:artifacts:c:/proj') ?? '[]');
    expect(stored).toHaveLength(1);
    expect(stored[0].path).toBe(`${ARTIFACTS}/plan.md`);

    // Simulate a reload: the store starts empty but localStorage survives.
    useArtifactStore.setState({ artifacts: [], projectKey: null, status: 'idle' });
    listDirectory.mockResolvedValue(listing(['plan.md']));
    const pending = useArtifactStore.getState().loadArtifacts(DIR);
    // The cached list is visible before the directory read resolves.
    expect(useArtifactStore.getState().artifacts).toHaveLength(1);
    expect(useArtifactStore.getState().status).toBe('loading');
    await pending;
  });

  it('does not persist file content', async () => {
    listDirectory.mockResolvedValue(listing(['plan.md']));
    viewerKind.mockResolvedValue({ kind: 'text' });
    await useArtifactStore.getState().loadArtifacts(DIR);
    const stored = JSON.parse(localStorage.getItem('haru:artifacts:c:/proj') ?? '[]');
    expect(stored[0].content).toBeUndefined();
  });

  it('keys a Windows path case-insensitively', async () => {
    listDirectory.mockResolvedValue(listing(['plan.md']));
    viewerKind.mockResolvedValue({ kind: 'text' });
    await useArtifactStore.getState().loadArtifacts('C:\\Proj\\');
    expect(localStorage.getItem('haru:artifacts:c:/proj')).not.toBeNull();
  });

  it('ignores corrupt persisted JSON', async () => {
    localStorage.setItem('haru:artifacts:c:/proj', '{ not json');
    listDirectory.mockResolvedValue(listing(['plan.md']));
    viewerKind.mockResolvedValue({ kind: 'text' });
    await useArtifactStore.getState().loadArtifacts(DIR);
    expect(useArtifactStore.getState().status).toBe('ready');
  });
});

describe('openArtifact', () => {
  it('reads the file body on demand', async () => {
    const artifact = { type: 'plan' as const, path: `${ARTIFACTS}/plan.md`, title: 'plan' };
    readFile.mockResolvedValue('# Plan\n\nbody');
    useArtifactStore.setState({ artifacts: [artifact], status: 'ready' });

    useArtifactStore.getState().openArtifact(artifact);
    await vi.waitFor(() => expect(useArtifactStore.getState().previewContent).toBe('# Plan\n\nbody'));
    expect(readFile).toHaveBeenCalledWith(`${ARTIFACTS}/plan.md`);
    expect(useArtifactStore.getState().previewLoading).toBe(false);
  });

  it('does not re-read when content is already loaded', async () => {
    const artifact = { type: 'plan' as const, path: `${ARTIFACTS}/plan.md`, title: 'plan', content: 'x' };
    useArtifactStore.getState().openArtifact(artifact);
    expect(readFile).not.toHaveBeenCalled();
    expect(useArtifactStore.getState().previewContent).toBe('x');
  });

  it('truncates a very large artifact', async () => {
    const artifact = { type: 'plan' as const, path: `${ARTIFACTS}/big.md`, title: 'big' };
    readFile.mockResolvedValue('x'.repeat(500_000));
    useArtifactStore.getState().openArtifact(artifact);
    await vi.waitFor(() => expect(useArtifactStore.getState().previewContent).toContain('truncated'));
    expect((useArtifactStore.getState().previewContent ?? '').length).toBeLessThan(500_000);
  });

  it('reports a read failure without clearing the open preview', async () => {
    const artifact = { type: 'plan' as const, path: `${ARTIFACTS}/gone.md`, title: 'gone' };
    readFile.mockRejectedValue(new Error('File does not exist'));
    useArtifactStore.getState().openArtifact(artifact);
    await vi.waitFor(() => expect(useArtifactStore.getState().error).toContain('File does not exist'));
    expect(useArtifactStore.getState().previewContent).toBeNull();
    expect(useArtifactStore.getState().previewLoading).toBe(false);
  });

  it('ignores a read that resolves after the user moved on', async () => {
    const a = { type: 'plan' as const, path: 'a.md', title: 'a' };
    const b = { type: 'plan' as const, path: 'b.md', title: 'b' };
    let release: (v: string) => void = () => {};
    readFile.mockImplementationOnce(() => new Promise((r) => { release = r; }));
    readFile.mockResolvedValueOnce('b body');

    useArtifactStore.getState().openArtifact(a);
    useArtifactStore.getState().openArtifact(b);
    await vi.waitFor(() => expect(useArtifactStore.getState().previewContent).toBe('b body'));
    release('a body');
    await Promise.resolve();
    expect(useArtifactStore.getState().previewContent).toBe('b body');
  });

  it('closes the preview', async () => {
    useArtifactStore.getState().openArtifact({ type: 'plan', path: 'a.md', title: 'a', content: 'x' });
    useArtifactStore.getState().closeArtifact();
    expect(useArtifactStore.getState().previewArtifact).toBeNull();
    expect(useArtifactStore.getState().previewContent).toBeNull();
  });
});

describe('deleteArtifact', () => {
  const one = { type: 'plan' as const, path: `${ARTIFACTS}/a.md`, title: 'a' };
  const two = { type: 'plan' as const, path: `${ARTIFACTS}/b.md`, title: 'b' };

  it('removes the row and deletes the file', async () => {
    useArtifactStore.setState({ artifacts: [one, two], status: 'ready', projectKey: 'c:/proj' });
    fsDeletePath.mockResolvedValue(undefined);

    await useArtifactStore.getState().deleteArtifact(one);

    expect(fsDeletePath).toHaveBeenCalledWith(`${ARTIFACTS}/a.md`);
    expect(useArtifactStore.getState().artifacts.map((a) => a.title)).toEqual(['b']);
    expect(JSON.parse(localStorage.getItem('haru:artifacts:c:/proj') ?? '[]')).toHaveLength(1);
  });

  it('removes the row before the delete resolves, then restores it on failure', async () => {
    useArtifactStore.setState({ artifacts: [one, two], status: 'ready', projectKey: 'c:/proj' });
    let reject: (v: unknown) => void = () => {};
    fsDeletePath.mockImplementationOnce(
      () => new Promise((_r, r) => { reject = r as (v: unknown) => void; }) as Promise<void>,
    );

    const pending = useArtifactStore.getState().deleteArtifact(one);
    expect(useArtifactStore.getState().artifacts.map((a) => a.title)).toEqual(['b']);

    reject(new Error('file is locked'));
    await expect(pending).rejects.toThrow('file is locked');
    expect(useArtifactStore.getState().artifacts.map((a) => a.title)).toEqual(['a', 'b']);
    expect(useArtifactStore.getState().error).toContain('Could not delete a');
  });
});

describe('findArtifact', () => {
  const items = [
    { type: 'plan' as const, path: 'C:/proj/.haru/artifacts/plan-a.md', title: 'plan a' },
    { type: 'design' as const, path: 'C:/proj/.haru/artifacts/design-b.md', title: 'design b' },
  ];

  it('matches an exact path', () => {
    expect(findArtifact(items, 'C:/proj/.haru/artifacts/plan-a.md')?.title).toBe('plan a');
  });

  it('matches a relative suffix', () => {
    expect(findArtifact(items, '.haru/artifacts/design-b.md')?.title).toBe('design b');
  });

  it('matches a bare file name', () => {
    expect(findArtifact(items, 'plan-a.md')?.title).toBe('plan a');
  });

  it('normalises backslashes', () => {
    expect(findArtifact(items, 'C:\\proj\\.haru\\artifacts\\plan-a.md')?.title).toBe('plan a');
  });

  it('is undefined for an unknown path', () => {
    expect(findArtifact(items, 'nope.md')).toBeUndefined();
  });
});
