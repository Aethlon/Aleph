/**
 * Pure-function coverage for src/lib/lsp/workspaceEdit.ts:
 * WorkspaceEdit normalization (changes / documentChanges / AnnotatedTextEdit),
 * range?DTO conversion, application ordering (descending + insertion-stable),
 * client-side overlap detection, and the open-model vs closed-file routing of
 * applyWorkspaceEdit.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

// -- Hoisted mocks ------------------------------------------------------------
const mockInvoke = vi.hoisted(() => vi.fn());
const mockGetModel = vi.hoisted(() => vi.fn());
const mockSetFileDirty = vi.hoisted(() => vi.fn());
const mockAddNotification = vi.hoisted(() => vi.fn());
const mockDirtyFiles = vi.hoisted(() => [] as string[]);

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));

vi.mock('monaco-editor', () => ({
  Uri: {
    parse: (uri: string) => ({ toString: () => uri, scheme: 'file' }),
  },
  editor: {
    getModel: (uri: unknown) => mockGetModel(uri),
  },
}));

vi.mock('../../../store', () => ({
  useStore: {
    getState: () => ({
      dirtyFiles: mockDirtyFiles,
      setFileDirty: mockSetFileDirty,
      addNotification: mockAddNotification,
    }),
  },
}));

import {
  applyWorkspaceEdit,
  detectOverlappingEdits,
  lspRangeToDto,
  normalizeWorkspaceEdit,
  pushLspTextEditsToModel,
  sortEditsDescending,
  uriToFsPath,
  type LspTextEdit,
} from '../workspaceEdit';

const range = (
  sl: number,
  sc: number,
  el: number,
  ec: number,
): { start: { line: number; character: number }; end: { line: number; character: number } } => ({
  start: { line: sl, character: sc },
  end: { line: el, character: ec },
});

const edit = (sl: number, sc: number, el: number, ec: number, newText: string): LspTextEdit => ({
  range: range(sl, sc, el, ec),
  newText,
});

beforeEach(() => {
  mockInvoke.mockReset();
  mockGetModel.mockReset();
  mockSetFileDirty.mockClear();
  mockAddNotification.mockClear();
  mockDirtyFiles.length = 0;
});

describe('uriToFsPath', () => {
  it('strips file:// from unix-style uris', () => {
    expect(uriToFsPath('file:///home/user/proj/main.rs')).toBe('/home/user/proj/main.rs');
  });

  it('unwraps windows drive uris to C:/…', () => {
    expect(uriToFsPath('file:///C:/Users/jenit/app.ts')).toBe('C:/Users/jenit/app.ts');
  });

  it('decodes percent-encoded segments', () => {
    expect(uriToFsPath('file:///C:/my%20project/a.ts')).toBe('C:/my project/a.ts');
  });

  it('passes through non-uri paths untouched', () => {
    expect(uriToFsPath('C:/plain/path.py')).toBe('C:/plain/path.py');
  });
});

describe('lspRangeToDto', () => {
  it('passes 0-based UTF-16 offsets straight through to the DTO', () => {
    expect(lspRangeToDto('C:/x/a.ts', range(3, 7, 3, 12), 'replacement')).toEqual({
      path: 'C:/x/a.ts',
      line: 3,
      character: 7,
      endLine: 3,
      endCharacter: 12,
      newText: 'replacement',
    });
  });

  it('does not mutate zero values (0-based line/char stay 0)', () => {
    const dto = lspRangeToDto('/a.md', range(0, 0, 0, 0), 'x');
    expect(dto.line).toBe(0);
    expect(dto.character).toBe(0);
  });
});

describe('normalizeWorkspaceEdit', () => {
  it('normalizes the changes-map shape', () => {
    const out = normalizeWorkspaceEdit({
      changes: {
        'file:///a.ts': [edit(0, 0, 0, 3, 'A'), edit(5, 1, 5, 2, 'B')],
        'file:///b.ts': [edit(1, 0, 1, 1, 'C')],
      },
    });
    expect(out).toHaveLength(2);
    expect(out[0]).toEqual({ uri: 'file:///a.ts', edits: [edit(0, 0, 0, 3, 'A'), edit(5, 1, 5, 2, 'B')] });
    expect(out[1]!.edits).toHaveLength(1);
  });

  it('normalizes the documentChanges shape (textDocument.uri)', () => {
    const out = normalizeWorkspaceEdit({
      documentChanges: [
        { textDocument: { uri: 'file:///a.ts' }, edits: [edit(2, 4, 2, 9, 'hello')] },
        { textDocument: { uri: 'file:///c.rs' }, edits: [edit(0, 0, 1, 0, 'whole')] },
      ],
    });
    expect(out).toEqual([
      { uri: 'file:///a.ts', edits: [edit(2, 4, 2, 9, 'hello')] },
      { uri: 'file:///c.rs', edits: [edit(0, 0, 1, 0, 'whole')] },
    ]);
  });

  it('preserves annotationId from AnnotatedTextEdit entries', () => {
    const annotated = { ...edit(0, 0, 0, 1, 'X'), annotationId: 'ann-42' };
    const out = normalizeWorkspaceEdit({
      documentChanges: [{ textDocument: { uri: 'file:///a.ts' }, edits: [annotated] }],
    });
    expect(out[0]!.edits[0]).toMatchObject({ newText: 'X', annotationId: 'ann-42' });
  });

  it('skips resource operations (create/rename/delete) and invalid edits', () => {
    const out = normalizeWorkspaceEdit({
      documentChanges: [
        { kind: 'create', uri: 'file:///new.ts' },
        { kind: 'rename', oldUri: 'file:///old.ts', newUri: 'file:///renamed.ts' },
        { textDocument: { uri: 'file:///a.ts' }, edits: [{ nope: true }, edit(0, 0, 0, 1, 'ok')] },
      ],
    });
    expect(out).toHaveLength(1);
    expect(out[0]!.uri).toBe('file:///a.ts');
    expect(out[0]!.edits).toEqual([edit(0, 0, 0, 1, 'ok')]);
  });

  it('merges edits when a uri appears in both shapes', () => {
    const out = normalizeWorkspaceEdit({
      changes: { 'file:///a.ts': [edit(1, 0, 1, 2, 'one')] },
      documentChanges: [{ textDocument: { uri: 'file:///a.ts' }, edits: [edit(9, 0, 9, 1, 'two')] }],
    });
    expect(out).toHaveLength(1);
    expect(out[0]!.edits).toEqual([edit(1, 0, 1, 2, 'one'), edit(9, 0, 9, 1, 'two')]);
  });

  it('returns an empty list for null/garbage input', () => {
    expect(normalizeWorkspaceEdit(null)).toEqual([]);
    expect(normalizeWorkspaceEdit(undefined)).toEqual([]);
    expect(normalizeWorkspaceEdit(42)).toEqual([]);
  });
});

describe('sortEditsDescending', () => {
  it('orders edits bottom-up so applying never shifts pending ranges', () => {
    const sorted = sortEditsDescending([edit(1, 0, 1, 2, 'early'), edit(8, 3, 8, 4, 'late'), edit(4, 0, 5, 0, 'mid')]);
    expect(sorted.map((e) => e.range.start.line)).toEqual([8, 4, 1]);
  });

  it('is insertion-stable for identical start positions', () => {
    const a = edit(2, 5, 2, 6, 'first');
    const b = edit(2, 5, 3, 0, 'second');
    const c = edit(2, 5, 2, 99, 'third');
    const sorted = sortEditsDescending([a, b, c]);
    expect(sorted).toEqual([a, b, c]);
  });

  it('compares characters within the same line', () => {
    const sorted = sortEditsDescending([edit(3, 2, 3, 4, 'b'), edit(3, 40, 3, 44, 'a')]);
    expect(sorted[0]!.range.start.character).toBe(40);
  });

  it('does not mutate the input array', () => {
    const input = [edit(0, 0, 0, 1, 'x'), edit(9, 0, 9, 1, 'y')];
    sortEditsDescending(input);
    expect(input.map((e) => e.range.start.line)).toEqual([0, 9]);
  });
});

describe('detectOverlappingEdits', () => {
  it('detects an insert strictly inside a replaced span', () => {
    const edits = [edit(0, 0, 0, 10, 'replace-all'), edit(0, 5, 0, 5, 'insert-inside')];
    expect(detectOverlappingEdits(edits)).toBe(true);
  });

  it('detects two intersecting replacements', () => {
    expect(detectOverlappingEdits([edit(0, 0, 0, 6, 'a'), edit(0, 4, 0, 9, 'b')])).toBe(true);
  });

  it('allows multiple pure inserts at the same position', () => {
    expect(detectOverlappingEdits([edit(0, 5, 0, 5, 'i1'), edit(0, 5, 0, 5, 'i2')])).toBe(false);
  });

  it('allows inserts at the exact boundary of another edit', () => {
    expect(detectOverlappingEdits([edit(0, 0, 0, 4, 'rep'), edit(0, 4, 0, 4, 'at-end')])).toBe(false);
  });

  it('allows disjoint ranges and multi-line spans that do not touch', () => {
    expect(detectOverlappingEdits([edit(0, 0, 0, 3, 'a'), edit(2, 0, 3, 0, 'b')])).toBe(false);
    expect(detectOverlappingEdits([edit(0, 0, 5, 0, 'big')])).toBe(false);
  });
});

describe('pushLspTextEditsToModel', () => {
  it('applies one composite pushEditOperations with 1-based monaco ranges, descending', () => {
    const model = { isDisposed: () => false, pushEditOperations: vi.fn() };
    const ok = pushLspTextEditsToModel(model as never, [edit(1, 4, 1, 8, 'B'), edit(5, 0, 6, 2, 'A')]);
    expect(ok).toBe(true);
    expect(model.pushEditOperations).toHaveBeenCalledTimes(1);
    const [, ops] = model.pushEditOperations.mock.calls[0]!;
    expect(ops).toEqual([
      { range: { startLineNumber: 6, startColumn: 1, endLineNumber: 7, endColumn: 3 }, text: 'A', forceMoveMarkers: false },
      { range: { startLineNumber: 2, startColumn: 5, endLineNumber: 2, endColumn: 9 }, text: 'B', forceMoveMarkers: false },
    ]);
  });

  it('returns false for an empty edit list without touching the model', () => {
    const model = { isDisposed: () => false, pushEditOperations: vi.fn() };
    expect(pushLspTextEditsToModel(model as never, [])).toBe(false);
    expect(model.pushEditOperations).not.toHaveBeenCalled();
  });
});

describe('applyWorkspaceEdit', () => {
  it('routes open models through pushEditOperations (undoable) and skips the backend', async () => {
    const model = { isDisposed: () => false, pushEditOperations: vi.fn() };
    mockGetModel.mockReturnValue(model);

    const summary = await applyWorkspaceEdit(
      normalizeWorkspaceEdit({ changes: { 'file:///C:/open.ts': [edit(2, 0, 2, 3, 'new')] } }),
    );

    expect(summary.openModels).toBe(1);
    expect(summary.filesWritten).toEqual([]);
    expect(summary.failed).toEqual([]);
    expect(mockInvoke).not.toHaveBeenCalled();
    expect(mockSetFileDirty).toHaveBeenCalledWith('C:/open.ts', true);
  });

  it('reuses an existing dirtyFiles entry regardless of separator style', async () => {
    const model = { isDisposed: () => false, pushEditOperations: vi.fn() };
    mockGetModel.mockReturnValue(model);
    mockDirtyFiles.push('C:\\open.ts');

    await applyWorkspaceEdit(
      normalizeWorkspaceEdit({ changes: { 'file:///C:/open.ts': [edit(0, 0, 0, 1, 'x')] } }),
    );

    expect(mockSetFileDirty).toHaveBeenCalledWith('C:\\open.ts', true);
  });

  it('sends closed files to apply_workspace_edit with pass-through 0-based DTOs', async () => {
    mockGetModel.mockReturnValue(null);
    mockInvoke.mockResolvedValue({ appliedFiles: ['C:/closed.rs'], failed: [] });

    const summary = await applyWorkspaceEdit(
      normalizeWorkspaceEdit({ changes: { 'file:///C:/closed.rs': [edit(4, 2, 5, 0, 'text')] } }),
    );

    expect(mockInvoke).toHaveBeenCalledWith('apply_workspace_edit', {
      edits: [{ path: 'C:/closed.rs', line: 4, character: 2, endLine: 5, endCharacter: 0, newText: 'text' }],
    });
    expect(summary.openModels).toBe(0);
    expect(summary.filesWritten).toEqual(['C:/closed.rs']);
    expect(summary.failed).toEqual([]);
  });

  it('handles mixed open + closed targets in one call', async () => {
    const model = { isDisposed: () => false, pushEditOperations: vi.fn() };
    mockGetModel.mockImplementation((uri: { toString(): string }) =>
      uri.toString() === 'file:///C:/open.ts' ? model : null,
    );
    mockInvoke.mockResolvedValue({ appliedFiles: ['C:/shut.ts'], failed: [] });

    const summary = await applyWorkspaceEdit(
      normalizeWorkspaceEdit({
        changes: {
          'file:///C:/open.ts': [edit(0, 0, 0, 0, 'o')],
          'file:///C:/shut.ts': [edit(1, 1, 1, 2, 'c')],
        },
      }),
    );

    expect(summary.openModels).toBe(1);
    expect(summary.filesWritten).toEqual(['C:/shut.ts']);
    expect(mockInvoke).toHaveBeenCalledTimes(1);
  });

  it('surfaces backend failures via addNotification and the summary', async () => {
    mockGetModel.mockReturnValue(null);
    mockInvoke.mockResolvedValue({ appliedFiles: [], failed: [{ path: 'C:/bad.go', error: 'permission denied' }] });

    const summary = await applyWorkspaceEdit(
      normalizeWorkspaceEdit({ changes: { 'file:///C:/bad.go': [edit(0, 0, 0, 1, 'g')] } }),
    );

    expect(summary.failed).toEqual([{ path: 'C:/bad.go', error: 'permission denied' }]);
    expect(mockAddNotification).toHaveBeenCalledWith(expect.stringContaining('C:/bad.go'), 'error');
  });

  it('reports every batched file when the invoke itself throws', async () => {
    mockGetModel.mockReturnValue(null);
    mockInvoke.mockRejectedValue(new Error('backend gone'));

    const summary = await applyWorkspaceEdit(
      normalizeWorkspaceEdit({
        changes: { 'file:///C:/a.txt': [edit(0, 0, 0, 1, 'a')], 'file:///C:/b.txt': [edit(0, 0, 0, 1, 'b')] },
      }),
    );

    expect(summary.filesWritten).toEqual([]);
    expect(summary.failed.map((f) => f.path).sort()).toEqual(['C:/a.txt', 'C:/b.txt']);
    expect(summary.failed.every((f) => f.error.includes('backend gone'))).toBe(true);
  });

  it('refuses ambiguous (overlapping) closed-file batches without invoking', async () => {
    mockGetModel.mockReturnValue(null);

    const summary = await applyWorkspaceEdit(
      normalizeWorkspaceEdit({
        changes: { 'file:///C:/clash.ts': [edit(0, 0, 0, 10, 'all'), edit(0, 5, 0, 5, 'inside')] },
      }),
    );

    expect(mockInvoke).not.toHaveBeenCalled();
    expect(summary.failed).toEqual([
      { path: 'C:/clash.ts', error: 'overlapping edits - refusing ambiguous write' },
    ]);
  });

  it('ignores empty normalized input entirely', async () => {
    const summary = await applyWorkspaceEdit([]);
    expect(mockInvoke).not.toHaveBeenCalled();
    expect(summary).toEqual({ openModels: 0, filesWritten: [], failed: [] });
  });
});
