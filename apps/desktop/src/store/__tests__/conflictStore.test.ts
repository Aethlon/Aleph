import { describe, it, expect, beforeEach, vi } from 'vitest';
import { fileConflictRegions, _resetConflictDecorationsForTesting } from '../../lib/editor/conflictDecorations';
import type { ConflictFile, ConflictReport, ResolveOutcome } from '../../lib/api/git';

// -- Mock the transport seam, like every other store test --------------------
const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { useConflictStore } from '../conflictStore';

// -- Fixtures -----------------------------------------------------------------

function region(index: number, ours: string, theirs: string): ConflictFile['regions'][number] {
  return {
    index,
    start_line: 2 + index * 13,
    end_line: 6 + index * 13,
    separator_line: 4 + index * 13,
    base_line: null,
    ours_start_line: 3 + index * 13,
    ours_end_line: 3 + index * 13,
    theirs_start_line: 5 + index * 13,
    theirs_end_line: 5 + index * 13,
    ours_label: 'HEAD',
    theirs_label: 'feature',
    ours_text: ours,
    theirs_text: theirs,
    base_text: null,
  };
}

function conflictFile(path: string, regions: ConflictFile['regions']): ConflictFile {
  return {
    path,
    regions,
    region_count: regions.length,
    base_oid: 'aaa',
    ours_oid: 'bbb',
    theirs_oid: 'ccc',
    missing_working_copy: false,
    binary: false,
    markers_unbalanced: false,
  };
}

function report(files: ConflictFile[]): ConflictReport {
  return {
    files,
    file_count: files.length,
    region_count: files.reduce((total, file) => total + file.region_count, 0),
  };
}

const TWO_REGIONS = conflictFile('f.txt', [region(0, 'OURS2', 'THEIRS2'), region(1, 'OURS11', 'THEIRS11')]);

function outcome(path: string, resolved: boolean, files: ConflictFile[], remainingRegions: number): ResolveOutcome {
  return { path, resolved, remaining_regions: remainingRegions, report: report(files) };
}

const DIR = '/test/repo';

beforeEach(() => {
  invokeMock.mockReset();
  _resetConflictDecorationsForTesting();
  useConflictStore.getState().clear();
});

describe('refresh', () => {
  it('takes the backend list verbatim and paints each conflicted path', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      return [];
    });

    await useConflictStore.getState().refresh(DIR);

    const state = useConflictStore.getState();
    expect(state.dir).toBe(DIR);
    expect(state.files.map((file) => file.path)).toEqual(['f.txt']);
    expect(state.regionCount).toBe(2);
    expect(state.loading).toBe(false);
    expect(state.error).toBeNull();
    expect(fileConflictRegions('f.txt')).toHaveLength(2);
  });

  it('keeps the last known list when the fetch fails', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      throw new Error('index.lock exists');
    });
    await useConflictStore.getState().refresh(DIR);

    invokeMock.mockImplementation(async () => {
      throw new Error('index.lock exists');
    });
    await useConflictStore.getState().refresh(DIR);

    const state = useConflictStore.getState();
    // A dead backend must not read as "nothing is conflicted".
    expect(state.files).toHaveLength(1);
    expect(state.error).toBe('index.lock exists');
    expect(fileConflictRegions('f.txt')).toHaveLength(2);
  });

  it('drops the previous project on a switch', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      return [];
    });
    await useConflictStore.getState().refresh(DIR);

    invokeMock.mockImplementation(async () => report([]));
    await useConflictStore.getState().refresh('/other/repo');

    expect(useConflictStore.getState().files).toEqual([]);
    expect(fileConflictRegions('f.txt')).toBeUndefined();
  });
});

describe('resolveRegion', () => {
  beforeEach(async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      return [];
    });
    await useConflictStore.getState().refresh(DIR);
  });

  it('keeps a half-resolved file conflicted, and still painted', async () => {
    // The backend resolved region 0 and reports what is left. This is the case
    // the panel must not "finish" on its own.
    const remaining = conflictFile('f.txt', [region(1, 'OURS11', 'THEIRS11')]);
    invokeMock.mockImplementation(async (cmd: string, args: { region: number; choice: { kind: string } }) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      if (cmd === 'git_resolve_conflict_region') {
        expect(args.region).toBe(0);
        expect(args.choice).toEqual({ kind: 'ours' });
        return outcome('f.txt', false, [remaining], 1);
      }
      return [];
    });

    const result = await useConflictStore.getState().resolveRegion('f.txt', 0, { kind: 'ours' });

    expect(result?.resolved).toBe(false);
    expect(result?.remaining_regions).toBe(1);
    const state = useConflictStore.getState();
    expect(state.files).toHaveLength(1);
    expect(state.files[0].region_count).toBe(1);
    expect(state.files[0].regions[0].ours_text).toBe('OURS11');
    // Still painted, with the one region that is still open.
    expect(fileConflictRegions('f.txt')).toHaveLength(1);
  });

  it('drops the row only once git says the path is resolved', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      if (cmd === 'git_resolve_conflict_region') return outcome('f.txt', true, [], 0);
      return [];
    });
    useConflictStore.getState().select('f.txt');

    const result = await useConflictStore.getState().resolveRegion('f.txt', 1, { kind: 'theirs' });

    expect(result?.resolved).toBe(true);
    expect(useConflictStore.getState().files).toEqual([]);
    expect(useConflictStore.getState().selectedPath).toBeNull();
    expect(fileConflictRegions('f.txt')).toBeUndefined();
  });

  it('leaves the conflict in place when the resolve fails', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      if (cmd === 'git_resolve_conflict_region') throw new Error('conflict 0 no longer exists in f.txt');
      return [];
    });

    const result = await useConflictStore.getState().resolveRegion('f.txt', 4, { kind: 'ours' });

    expect(result).toBeNull();
    const state = useConflictStore.getState();
    expect(state.files).toHaveLength(1);
    expect(state.files[0].region_count).toBe(2);
    expect(state.error).toContain('no longer exists');
    expect(state.busyPath).toBeNull();
  });
});

describe('resolveFile', () => {
  beforeEach(async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      return [];
    });
    await useConflictStore.getState().refresh(DIR);
  });

  it('applies the backend report for an accept-all', async () => {
    invokeMock.mockImplementation(async (cmd: string, args: { path: string; side: string }) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      if (cmd === 'git_resolve_conflict_file') {
        expect(args.path).toBe('f.txt');
        expect(args.side).toBe('ours');
        return outcome('f.txt', true, [], 0);
      }
      return [];
    });

    const result = await useConflictStore.getState().resolveFile('f.txt', 'ours');

    expect(result?.resolved).toBe(true);
    expect(useConflictStore.getState().files).toEqual([]);
  });

  it('reports a refused accept-all without touching the list', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'git_conflicts') return report([TWO_REGIONS]);
      if (cmd === 'git_resolve_conflict_file') throw new Error('f.txt has conflict markers that do not close into whole blocks');
      return [];
    });

    const result = await useConflictStore.getState().resolveFile('f.txt', 'theirs');

    expect(result).toBeNull();
    expect(useConflictStore.getState().files).toHaveLength(1);
    expect(useConflictStore.getState().error).toContain('do not close into whole blocks');
  });
});