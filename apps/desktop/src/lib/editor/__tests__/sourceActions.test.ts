/**
 * Source actions: what is matched out of a server's action list, and what each
 * outcome means.
 *
 * The two rules these lock down are the ones a wrong answer would corrupt code
 * over: never match a *different* refactoring than the one that was asked for
 * (no "reorder imports" for organize, no `refactor.extract` prefix standing in
 * for `refactor.extract.function`), and never fall back to "the server's first
 * action" when nothing matches.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mockApplyWorkspaceEdit = vi.hoisted(() => vi.fn());

vi.mock('../../lsp/workspaceEdit', () => ({
  applyWorkspaceEdit: (...args: unknown[]) => mockApplyWorkspaceEdit(...args),
  // Identity is enough here: normalizeWorkspaceEdit has its own test file, and
  // what matters below is *that* the raw reply reached the applier.
  normalizeWorkspaceEdit: (raw: unknown) => raw ?? [],
}));

import {
  describeSourceAction,
  kindMatches,
  matchesAction,
  runCursorSourceAction,
  runRangeSourceAction,
  EXTRACT_FUNCTION_MATCHER,
  INLINE_FUNCTION_MATCHER,
  ORGANIZE_IMPORTS_MATCHER,
  type SourceActionClient,
  type SourceActionRequest,
} from '../sourceActions';

const request: SourceActionRequest = {
  ext: 'ts',
  uri: 'file:///C:/proj/a.ts',
  startLine: 4,
  startCharacter: 2,
  endLine: 4,
  endCharacter: 2,
  serverLabel: 'TypeScript',
};

const WS_EDIT = { changes: { 'file:///C:/proj/a.ts': [{ range: {}, newText: 'x' }] } };

function stubClient(over: Partial<SourceActionClient> = {}): SourceActionClient {
  return {
    isRunning: () => true,
    getCodeActions: vi.fn(async () => []),
    applyCodeActionByTitle: vi.fn(async () => WS_EDIT),
    applySourceAction: vi.fn(async () => null),
    ...over,
  } as unknown as SourceActionClient;
}

beforeEach(() => {
  mockApplyWorkspaceEdit.mockReset();
  mockApplyWorkspaceEdit.mockResolvedValue({ openModels: 1, filesWritten: [], failed: [] });
});

describe('kindMatches', () => {
  it('matches the kind itself and its dotted children', () => {
    expect(kindMatches('source.organizeImports', 'source.organizeImports')).toBe(true);
    expect(kindMatches('source.organizeImports.ts', 'source.organizeImports')).toBe(true);
    expect(kindMatches('source', 'source.organizeImports')).toBe(false);
  });

  it('is dot-aware so a prefix cannot swallow a sibling kind', () => {
    // refactor.extract must not claim refactor.extractAll.
    expect(kindMatches('refactor.extractAll', 'refactor.extract')).toBe(false);
    expect(kindMatches('refactor.extract.block', 'refactor.extract')).toBe(true);
  });

  it('never matches an empty kind or an empty needle', () => {
    expect(kindMatches('', 'source')).toBe(false);
    expect(kindMatches('source', '')).toBe(false);
  });
});

describe('matchesAction', () => {
  it('matches organize imports by kind', () => {
    expect(matchesAction({ kind: 'source.organizeImports' }, ORGANIZE_IMPORTS_MATCHER)).toBe(true);
  });

  it('matches organize imports by title for a bare Command', () => {
    // The spec allows a Command with no kind; the title is the only identity.
    expect(matchesAction({ command: 'x' , title: 'Organize Imports' }, ORGANIZE_IMPORTS_MATCHER)).toBe(true);
    expect(matchesAction({ title: 'Organize Imports' }, ORGANIZE_IMPORTS_MATCHER)).toBe(true);
  });

  it('refuses a sort/reorder offered under a similar name', () => {
    // rust-analyzer's `rust::reorderImports` is a different refactoring.
    expect(matchesAction({ title: 'Reorder imports' }, ORGANIZE_IMPORTS_MATCHER)).toBe(false);
    expect(matchesAction({ title: 'Sort imports' }, ORGANIZE_IMPORTS_MATCHER)).toBe(false);
    expect(matchesAction({ kind: 'source.sortImports' }, ORGANIZE_IMPORTS_MATCHER)).toBe(false);
  });

  it('does not let extract-function match a block extraction', () => {
    expect(matchesAction({ kind: 'refactor.extract.function' }, EXTRACT_FUNCTION_MATCHER)).toBe(true);
    expect(matchesAction({ kind: 'refactor.extract.block' }, EXTRACT_FUNCTION_MATCHER)).toBe(false);
    expect(matchesAction({ kind: 'refactor.extract.statement' }, EXTRACT_FUNCTION_MATCHER)).toBe(false);
    expect(matchesAction({ kind: 'refactor.inline' }, EXTRACT_FUNCTION_MATCHER)).toBe(false);
  });

  it('accepts inline method as well as inline function', () => {
    expect(matchesAction({ title: 'Inline method' }, INLINE_FUNCTION_MATCHER)).toBe(true);
    expect(matchesAction({ kind: 'refactor.inline.method' }, INLINE_FUNCTION_MATCHER)).toBe(true);
    expect(matchesAction({ kind: 'refactor.inline.function' }, INLINE_FUNCTION_MATCHER)).toBe(true);
    // Inlining a *variable* is a different refactoring from inlining a call.
    expect(matchesAction({ kind: 'refactor.inline.variable' }, INLINE_FUNCTION_MATCHER)).toBe(false);
  });

  it('ignores a malformed action instead of throwing', () => {
    for (const action of [null, undefined, 'Organize Imports', 7, { title: 7 }, { kind: 9 }]) {
      expect(matchesAction(action, ORGANIZE_IMPORTS_MATCHER)).toBe(false);
    }
  });
});

describe('runCursorSourceAction (organize imports)', () => {
  it('applies the matching action through the shared code-action path', async () => {
    const getCodeActions = vi.fn(async () => [
      { title: 'Fix all', kind: 'source.fixAll' },
      { title: 'Organize Imports', kind: 'source.organizeImports' },
    ]);
    const applyCodeActionByTitle = vi.fn(async () => WS_EDIT);
    const client = stubClient({ getCodeActions, applyCodeActionByTitle });

    const outcome = await runCursorSourceAction(client, request, ORGANIZE_IMPORTS_MATCHER);
    expect(outcome).toMatchObject({ status: 'applied', title: 'Organize Imports' });
    // Index 1, not the server's first action.
    expect(applyCodeActionByTitle).toHaveBeenCalledWith('ts', 1, 'Organize Imports', expect.anything());
    expect(mockApplyWorkspaceEdit).toHaveBeenCalledTimes(1);
  });

  it('reports not-offered instead of running something else', async () => {
    const applyCodeActionByTitle = vi.fn();
    const client = stubClient({
      getCodeActions: vi.fn(async () => [{ title: 'Fix all', kind: 'source.fixAll' }]),
      applyCodeActionByTitle,
    });
    const outcome = await runCursorSourceAction(client, request, ORGANIZE_IMPORTS_MATCHER);
    expect(outcome).toMatchObject({ status: 'not-offered', server: 'TypeScript' });
    expect(applyCodeActionByTitle).not.toHaveBeenCalled();
    expect(mockApplyWorkspaceEdit).not.toHaveBeenCalled();
  });

  it('reports no-server when the language has no process', async () => {
    const getCodeActions = vi.fn();
    const client = stubClient({ isRunning: () => false, getCodeActions });
    const outcome = await runCursorSourceAction(client, request, ORGANIZE_IMPORTS_MATCHER);
    expect(outcome.status).toBe('no-server');
    expect(getCodeActions).not.toHaveBeenCalled();
  });

  it('reports no-edit when the server answered with an empty WorkspaceEdit', async () => {
    const client = stubClient({
      getCodeActions: vi.fn(async () => [{ title: 'Organize Imports', kind: 'source.organizeImports' }]),
      applyCodeActionByTitle: vi.fn(async () => null),
    });
    const outcome = await runCursorSourceAction(client, request, ORGANIZE_IMPORTS_MATCHER);
    expect(outcome.status).toBe('no-edit');
    expect(mockApplyWorkspaceEdit).not.toHaveBeenCalled();
  });

  it('reports a failure when the edit could not be written', async () => {
    mockApplyWorkspaceEdit.mockResolvedValue({
      openModels: 0,
      filesWritten: [],
      failed: [{ path: 'C:/proj/b.ts', error: 'overlapping edits' }],
    });
    const client = stubClient({
      getCodeActions: vi.fn(async () => [{ title: 'Organize Imports', kind: 'source.organizeImports' }]),
    });
    const outcome = await runCursorSourceAction(client, request, ORGANIZE_IMPORTS_MATCHER);
    expect(outcome).toMatchObject({ status: 'failed', failedFiles: ['C:/proj/b.ts'] });
  });

  it('passes the request point through as the code-action lookup key', async () => {
    const getCodeActions = vi.fn(async () => []);
    await runCursorSourceAction(
      stubClient({ getCodeActions }),
      { ...request, diagnostics: [{ message: 'unused' }] },
      ORGANIZE_IMPORTS_MATCHER,
    );
    expect(getCodeActions).toHaveBeenCalledWith('ts', 'file:///C:/proj/a.ts', 4, 2, [
      { message: 'unused' },
    ]);
  });
});

describe('runRangeSourceAction (extract / inline)', () => {
  const selection: SourceActionRequest = {
    ...request,
    startLine: 4,
    startCharacter: 2,
    endLine: 9,
    endCharacter: 3,
  };

  it('sends the real selection, not a zero-width point', async () => {
    const applySourceAction = vi.fn(async () => ({
      title: 'Extract function',
      kind: 'refactor.extract.function',
      edit: WS_EDIT,
    }));
    const client = stubClient({ applySourceAction });
    const outcome = await runRangeSourceAction(client, selection, EXTRACT_FUNCTION_MATCHER);

    expect(outcome).toMatchObject({ status: 'applied', title: 'Extract function' });
    expect(applySourceAction).toHaveBeenCalledWith('ts', {
      uri: 'file:///C:/proj/a.ts',
      startLine: 4,
      startCharacter: 2,
      endLine: 9,
      endCharacter: 3,
      kindPrefixes: ['refactor.extract.function'],
      titles: ['extract function'],
      diagnostics: [],
    });
    expect(mockApplyWorkspaceEdit).toHaveBeenCalledWith(WS_EDIT);
  });

  it('sends every accepted inline kind, not just one', async () => {
    const applySourceAction = vi.fn(async () => null);
    await runRangeSourceAction(stubClient({ applySourceAction }), selection, INLINE_FUNCTION_MATCHER);
    expect(applySourceAction).toHaveBeenCalledWith(
      'ts',
      expect.objectContaining({ kindPrefixes: ['refactor.inline.function', 'refactor.inline.method'] }),
    );
  });

  it('reports not-offered when the server has no such refactoring', async () => {
    const client = stubClient({ applySourceAction: vi.fn(async () => null) });
    const outcome = await runRangeSourceAction(client, selection, EXTRACT_FUNCTION_MATCHER);
    expect(outcome).toMatchObject({ status: 'not-offered', server: 'TypeScript' });
    expect(mockApplyWorkspaceEdit).not.toHaveBeenCalled();
  });

  it('reports no-edit for a command-only action that produced no edit', async () => {
    const client = stubClient({
      applySourceAction: vi.fn(async () => ({ title: 'Extract function', kind: '', edit: null })),
    });
    const outcome = await runRangeSourceAction(client, selection, EXTRACT_FUNCTION_MATCHER);
    expect(outcome.status).toBe('no-edit');
    expect(mockApplyWorkspaceEdit).not.toHaveBeenCalled();
  });

  it('reports no-server before asking anything', async () => {
    const applySourceAction = vi.fn();
    const client = stubClient({ isRunning: () => false, applySourceAction });
    const outcome = await runRangeSourceAction(client, selection, INLINE_FUNCTION_MATCHER);
    expect(outcome.status).toBe('no-server');
    expect(applySourceAction).not.toHaveBeenCalled();
  });
});

describe('describeSourceAction', () => {
  it('names the action the server actually ran', () => {
    expect(
      describeSourceAction({ status: 'applied', title: 'Organize Imports' }, 'Organize Imports'),
    ).toEqual({ message: 'Organize Imports — Organize Imports.', level: 'success' });
  });

  it('says who did not offer it', () => {
    expect(
      describeSourceAction({ status: 'not-offered', server: 'rust-analyzer' }, 'Extract Function'),
    ).toEqual({
      message: 'rust-analyzer did not offer "Extract Function" here.',
      level: 'info',
    });
  });

  it('is a sentence per terminal state', () => {
    const cases = [
      'no-server',
      'no-selection',
      'not-offered',
      'no-edit',
      'failed',
    ] as const;
    for (const status of cases) {
      const { message, level } = describeSourceAction({ status, server: 'gopls', error: 'boom' }, 'Inline Function');
      expect(message.length).toBeGreaterThan(10);
      expect(['info', 'error', 'success']).toContain(level);
    }
    expect(describeSourceAction({ status: 'failed', error: 'boom' }, 'Extract Function').message).toContain('boom');
    expect(describeSourceAction({ status: 'no-selection' }, 'Extract Function').message).toContain('selection');
  });
});
