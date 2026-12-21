/**
 * Reference previews: one disk read per FILE, not per hit.
 *
 * A 200-reference search that lands in one generated bundle used to read that
 * file 200 times - once per row - because the preview was fetched inside the
 * per-hit loop. The answer is per-file text sliced per line.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest';

const readFileMock = vi.fn();
vi.mock('../../../lib/api/files', () => ({
  readFile: (...args: unknown[]) => readFileMock(...args),
}));

const getReferences = vi.fn();
vi.mock('../../../lib/lsp/lspClient', () => ({
  getLspClient: () => ({ getReferences }),
}));

vi.mock('../../../lib/editor/monacoSetup', () => ({
  extForName: (path: string) => (/\.([A-Za-z0-9]+)$/.exec(path)?.[1] ?? '').toLowerCase(),
  pathToUri: (path: string) => `file:///${path.replace(/\\/g, '/')}`,
}));

import { collectReferences } from '../findUsages';

const PATH = 'C:/proj/a.ts';

function location(line: number, character = 0) {
  return { uri: `file:///${PATH}`, range: { start: { line, character } } };
}

describe('collectReferences', () => {
  beforeEach(() => {
    readFileMock.mockReset();
    getReferences.mockReset();
  });

  it('reads each file once for all of its hits', async () => {
    getReferences.mockResolvedValue([location(0), location(2), location(4)]);
    readFileMock.mockResolvedValue('one\ntwo\nthree\nfour\nfive');

    const result = await collectReferences({ path: PATH, line: 1, column: 1 }, null);

    expect(readFileMock).toHaveBeenCalledTimes(1);
    expect(result.ok).toBe(true);
    expect(result.groups).toHaveLength(1);
    expect(result.groups[0].hits.map((hit) => hit.preview)).toEqual(['one', 'three', 'five']);
  });

  it('says the server did not answer instead of claiming there are none', async () => {
    getReferences.mockRejectedValue(new Error('server not running'));

    const result = await collectReferences({ path: PATH, line: 1, column: 1 }, null);

    expect(result.ok).toBe(false);
    expect(result.groups).toEqual([]);
  });

  it('keeps a hit whose file could not be read, with an empty preview', async () => {
    getReferences.mockResolvedValue([location(1)]);
    readFileMock.mockRejectedValue(new Error('gone'));

    const result = await collectReferences({ path: PATH, line: 1, column: 1 }, null);

    expect(result.ok).toBe(true);
    expect(result.groups[0].hits).toEqual([{ line: 2, column: 1, preview: '' }]);
  });
});
