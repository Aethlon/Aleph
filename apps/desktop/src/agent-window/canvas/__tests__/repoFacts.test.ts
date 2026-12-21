import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { scmBranches, scmChangedFiles, scmWorktrees, type ScmBranchItem } from '../../../lib/api/scm';
import {
  REPO_FACTS_CACHE_CAP,
  clearRepoFactsCache,
  invalidateRepoFacts,
  loadRepoFacts,
  readRepoFacts,
  repoFactsKey,
  subscribeRepoFacts,
} from '../repoFacts';

vi.mock('../../../lib/api/scm', () => ({
  scmBranches: vi.fn(),
  scmWorktrees: vi.fn(),
  scmChangedFiles: vi.fn(),
}));

function branch(name: string, isCurrent = false): ScmBranchItem {
  return {
    name,
    fullName: `refs/heads/${name}`,
    isCurrent,
    isRemote: false,
    upstream: null,
    ahead: 0,
    behind: 0,
    targetSha: 'abc',
    lastCommitSummary: '',
    lastCommitTime: 1,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe('repoFacts cache', () => {
  beforeEach(() => {
    clearRepoFactsCache();
    vi.mocked(scmBranches).mockResolvedValue([branch('main', true)]);
    vi.mocked(scmWorktrees).mockResolvedValue([]);
    vi.mocked(scmChangedFiles).mockResolvedValue([]);
  });

  afterEach(() => {
    clearRepoFactsCache();
    vi.clearAllMocks();
  });

  it('normalizes Windows and trailing separators to one repository key', () => {
    expect(repoFactsKey('C:\\Work\\Repo\\')).toBe(repoFactsKey('c:/work/repo'));
    expect(repoFactsKey('')).toBeNull();
  });

  it('deduplicates concurrent reads and serves the cached snapshot', async () => {
    const first = loadRepoFacts('C:/work/haru');
    const second = loadRepoFacts('c:\\work\\haru\\');
    expect(scmBranches).toHaveBeenCalledTimes(1);
    const [a, b] = await Promise.all([first, second]);
    expect(a).toEqual(b);
    expect(a.status).toBe('ready');
    expect(scmBranches).toHaveBeenCalledWith('C:/work/haru');
    expect(readRepoFacts('c:/work/haru')?.branches[0].name).toBe('main');
  });

  it('does not let a stale in-flight read overwrite an invalidation', async () => {
    const branches = deferred<ScmBranchItem[]>();
    vi.mocked(scmBranches).mockReturnValue(branches.promise);
    const pending = loadRepoFacts('C:/work/haru');
    invalidateRepoFacts('C:/work/haru');
    expect(readRepoFacts('C:/work/haru')).toBeNull();

    branches.resolve([branch('stale', true)]);
    await pending;
    expect(readRepoFacts('C:/work/haru')).toBeNull();
    expect(scmBranches).toHaveBeenCalledTimes(1);
  });

  it('force refresh bypasses a fresh cache and notifies subscribers', async () => {
    await loadRepoFacts('C:/work/haru');
    const seen: Array<string | null> = [];
    const unsubscribe = subscribeRepoFacts((key) => seen.push(key));

    await loadRepoFacts('C:/work/haru');
    expect(scmBranches).toHaveBeenCalledTimes(1);

    vi.mocked(scmBranches).mockResolvedValue([branch('main', true), branch('next')]);
    const fresh = await loadRepoFacts('C:/work/haru', { force: true });
    expect(scmBranches).toHaveBeenCalledTimes(2);
    expect(fresh.branches).toHaveLength(2);
    expect(seen).toContain(repoFactsKey('C:/work/haru'));
    unsubscribe();
  });

  it('records a readable error without throwing the caller', async () => {
    vi.mocked(scmBranches).mockRejectedValue(new Error('fatal: not a git repository'));
    const snapshot = await loadRepoFacts('C:/work/haru');
    expect(snapshot.status).toBe('error');
    expect(snapshot.error).toMatch(/not a git repository/);
    expect(readRepoFacts('C:/work/haru')?.status).toBe('error');
  });

  it('bounds retained repositories with an LRU', async () => {
    for (let index = 0; index < REPO_FACTS_CACHE_CAP + 5; index += 1) {
      await loadRepoFacts(`C:/work/repo-${index}`);
    }
    expect(readRepoFacts('C:/work/repo-0')).toBeNull();
    expect(readRepoFacts(`C:/work/repo-${REPO_FACTS_CACHE_CAP + 4}`)).toBeTruthy();
  });
});
