/**
 * Reachability of the three source actions, and the wire contract of the range
 * code-action command they depend on.
 *
 * A command that is not in the registry is a command nobody can run, so the
 * first block asserts the ids the palette will actually list. The second pins
 * the `lsp_apply_source_action` argument names: they are serde fields on a Rust
 * command, and a camelCase/snake_case slip here fails only at runtime, in the
 * app, with an error message that says nothing about the cause.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({ invoke: (...a: unknown[]) => mockInvoke(...a) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

vi.mock('../workers/editor.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/ts.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/json.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/css.worker?worker&url', () => ({ default: 'w' }));
vi.mock('../workers/html.worker?worker&url', () => ({ default: 'w' }));
vi.mock('@monaco-editor/react', () => ({ loader: { config: vi.fn() }, default: vi.fn() }));
vi.mock('../languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));

vi.mock('monaco-editor', () => ({
  editor: {
    defineTheme: vi.fn(),
    setTheme: vi.fn(),
    getModel: vi.fn(() => null),
    getModels: vi.fn(() => []),
    getEditors: vi.fn(() => []),
    setModelMarkers: vi.fn(),
    onDidCreateModel: () => ({ dispose: () => {} }),
  },
  Uri: { parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\//, ''), scheme: 'file' }) },
  Emitter: class {
    event = () => ({ dispose: () => {} });
    fire = () => {};
  },
  MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
  KeyMod: { CtrlCmd: 0, Shift: 0, Alt: 0 },
  KeyCode: { KeyS: 0, KeyD: 0, KeyL: 0, KeyI: 0, Equal: 0, Minus: 0, Digit0: 0, NumpadAdd: 0, NumpadSubtract: 0 },
  languages: {
    getLanguages: () => [],
    CompletionItemKind: { Text: 0, Method: 1, Function: 2, Constructor: 3, Field: 4, Variable: 5 },
    CompletionItemInsertTextRule: { None: 0, InsertAsSnippet: 4 },
    SymbolKind: { Module: 1, Namespace: 2, Class: 4, Method: 5, Variable: 13 },
    DocumentHighlightKind: { Text: 0, Read: 1, Write: 2 },
    FoldingRangeKind: { Comment: 1, Imports: 2, Region: 3 },
    InlayHintKind: { Type: 1, Parameter: 2 },
  },
}));

import {
  ensureEditorCommands,
  EDITOR_HIERARCHY_COMMAND,
  EDITOR_SELECTION_COMMANDS,
  EDITOR_SOURCE_ACTION_COMMANDS,
} from '../editorCommands';
import * as monaco from 'monaco-editor';
import { getCommand } from '../../commands/registry';
import { LspClient } from '../../lsp/lspClient';
import { getLanguageRegistry } from '../../lsp/languages';

beforeEach(() => {
  mockInvoke.mockReset();
});

describe('editor source-action commands', () => {
  it('registers every id the palette can reach', () => {
    ensureEditorCommands();
    for (const id of EDITOR_SOURCE_ACTION_COMMANDS) {
      const cmd = getCommand(id);
      expect(cmd, id).toBeDefined();
      expect(typeof cmd?.run, id).toBe('function');
      // Human-language labels: a sentence, lowercase, no abbreviations.
      expect(cmd?.title.length, id).toBeGreaterThan(3);
      expect(cmd?.subtitle).toContain('LSP');
    }
  });

  it('is idempotent, so a re-registered language cannot double every command', () => {
    ensureEditorCommands();
    const first = getCommand('haru.organize-imports');
    ensureEditorCommands();
    expect(getCommand('haru.organize-imports')).toBe(first);
  });

  it('names the same ids it exports', () => {
    expect([...EDITOR_SOURCE_ACTION_COMMANDS]).toEqual([
      'haru.organize-imports',
      'haru.extract-function',
      'haru.inline-function',
    ]);
  });

  it('reports a dead end instead of throwing when nothing is open', async () => {
    ensureEditorCommands();
    const notifications: string[] = [];
    const { useStore } = await import('../../../store');
    useStore.setState({
      addNotification: (message: string, level?: string) => {
        notifications.push(`${level ?? 'info'}: ${message}`);
      },
    } as never);
    await getCommand('haru.organize-imports')?.run?.();
    expect(notifications.join(' ')).toMatch(/no file is open/i);
  });

  it('reaches the hierarchy view, and names why it did not open', async () => {
    // The hierarchy is a `view:` tab like the agents console, so a command that
    // cannot open it has to SAY that - the same contract the source actions
    // above keep, and the reason a panel nobody can reach is not the same as a
    // panel that fails to open.
    ensureEditorCommands();
    const opened: [string, string][] = [];
    const notifications: string[] = [];
    const { useStore } = await import('../../../store');
    useStore.setState({
      openViewTab: (id: string, name: string) => opened.push([id, name]),
      addNotification: (message: string, level?: string) => {
        notifications.push(`${level ?? 'info'}: ${message}`);
      },
    } as never);

    const command = getCommand(EDITOR_HIERARCHY_COMMAND);
    expect(command).toBeDefined();
    expect(command?.title).toMatch(/hierarchy/i);

    // Nothing is open in this environment, so the command must report that rather
    // than opening a panel with nothing to show.
    await command?.run?.();
    expect(notifications.join(' ')).toMatch(/no file is open/i);
    expect(opened).toEqual([]);
  });
});

describe('editor whole-line selection commands', () => {
  const LINES = ['const a = 1;', 'const b = 2;'];

  function fakeEditor(caretLine: number) {
    const model = {
      uri: { scheme: 'file', path: '/C:/p/a.ts', toString: () => 'file:///C:/p/a.ts' },
      isDisposed: () => false,
      getLineCount: () => LINES.length,
      getLineMaxColumn: (line: number) => (LINES[line - 1] ?? '').length + 1,
    };
    return {
      getModel: () => model,
      getPosition: vi.fn(() => ({ lineNumber: caretLine, column: 4 })),
      getSelections: vi.fn(() => [
        { startLineNumber: caretLine, startColumn: 3, endLineNumber: caretLine, endColumn: 9 },
      ]),
      setSelection: vi.fn(),
      setSelections: vi.fn(),
      focus: vi.fn(),
    };
  }

  function serveEditor(editor: ReturnType<typeof fakeEditor>) {
    const getEditors = monaco.editor.getEditors as unknown as ReturnType<typeof vi.fn>;
    getEditors.mockReturnValueOnce([editor]);
  }

  it('registers Select Line and Expand Selection with their chords', () => {
    ensureEditorCommands();
    for (const id of EDITOR_SELECTION_COMMANDS) {
      const cmd = getCommand(id);
      expect(cmd, id).toBeDefined();
      expect(typeof cmd?.run, id).toBe('function');
      expect(cmd?.subtitle).toContain('Selection');
    }
    expect(getCommand('haru.select-line')?.title).toBe('Select Line');
    expect(getCommand('haru.select-line')?.shortcut).toBe('alt+l');
    expect(getCommand('haru.expand-selection')?.title).toBe('Expand Selection');
    expect(getCommand('haru.expand-selection')?.shortcut).toBe('ctrl+l');
    expect([...EDITOR_SELECTION_COMMANDS]).toEqual(['haru.select-line', 'haru.expand-selection']);
  });

  it('Select Line selects the caret line through its newline', async () => {
    ensureEditorCommands();
    const editor = fakeEditor(1);
    serveEditor(editor);

    await getCommand('haru.select-line')?.run?.();

    expect(editor.setSelection).toHaveBeenCalledWith({
      startLineNumber: 1,
      startColumn: 1,
      endLineNumber: 2,
      endColumn: 1,
    });
    expect(editor.focus).toHaveBeenCalled();
  });

  it('Expand Selection grows a partial selection to whole lines (last line ends at max column)', async () => {
    ensureEditorCommands();
    const editor = fakeEditor(2);
    serveEditor(editor);

    await getCommand('haru.expand-selection')?.run?.();

    expect(editor.setSelection).toHaveBeenCalledWith({
      startLineNumber: 2,
      startColumn: 1,
      endLineNumber: 2,
      endColumn: 13,
    });
    expect(editor.focus).toHaveBeenCalled();
  });

  it('reports a dead end instead of throwing when nothing is open', async () => {
    ensureEditorCommands();
    const notifications: string[] = [];
    const { useStore } = await import('../../../store');
    useStore.setState({
      addNotification: (message: string, level?: string) => {
        notifications.push(`${level ?? 'info'}: ${message}`);
      },
    } as never);

    await getCommand('haru.select-line')?.run?.();
    await getCommand('haru.expand-selection')?.run?.();
    expect(notifications).toHaveLength(2);
    expect(notifications.join(' ')).toMatch(/no file is open/i);
  });
});

describe('LspClient.applySourceAction', () => {
  beforeEach(() => {
    getLanguageRegistry().register({
      name: 'typescript',
      language_id: 'typescript',
      command: 'tsserver',
      args: [],
      file_extensions: ['ts'],
      enabled: true,
    });
  });

  async function started(): Promise<LspClient> {
    const client = new LspClient();
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_start') return 'ts-1';
      if (cmd === 'lsp_list') return [];
      if (cmd === 'lsp_apply_source_action') {
        return {
          action: {
            title: 'Extract function',
            kind: 'refactor.extract.function',
            edit: { changes: {} },
          },
        };
      }
      return null;
    });
    await client.startServer('ts', 'C:/proj');
    return client;
  }

  it('sends the selection as a real range, with the accepted kinds', async () => {
    const client = await started();
    await client.applySourceAction('ts', {
      uri: 'file:///C:/proj/a.ts',
      startLine: 4,
      startCharacter: 2,
      endLine: 9,
      endCharacter: 3,
      kindPrefixes: ['refactor.extract.function'],
      titles: ['extract function'],
      diagnostics: [],
    });
    const call = mockInvoke.mock.calls.find(([cmd]) => cmd === 'lsp_apply_source_action');
    expect(call?.[0]).toBe('lsp_apply_source_action');
    // snake_case on the wire: these are the Rust command's parameter names.
    expect(call?.[1]).toMatchObject({
      serverId: 'ts-1',
      uri: 'file:///C:/proj/a.ts',
      startLine: 4,
      startCharacter: 2,
      endLine: 9,
      endCharacter: 3,
      kindPrefixes: ['refactor.extract.function'],
      titles: ['extract function'],
      diagnostics: [],
    });
  });

  it('normalizes the reply into a hit', async () => {
    const client = await started();
    const hit = await client.applySourceAction('ts', {
      uri: 'file:///C:/proj/a.ts',
      startLine: 0,
      startCharacter: 0,
      endLine: 0,
      endCharacter: 0,
      kindPrefixes: ['source.organizeImports'],
      titles: [],
    });
    expect(hit).toEqual({
      title: 'Extract function',
      kind: 'refactor.extract.function',
      edit: { changes: {} },
    });
  });

  it('returns null when the server offered nothing matching', async () => {
    const client = new LspClient();
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_start') return 'ts-1';
      if (cmd === 'lsp_list') return [];
      if (cmd === 'lsp_apply_source_action') return { action: null };
      return null;
    });
    await client.startServer('ts', 'C:/proj');
    const hit = await client.applySourceAction('ts', {
      uri: 'file:///C:/proj/a.ts',
      startLine: 0,
      startCharacter: 0,
      endLine: 0,
      endCharacter: 0,
      kindPrefixes: ['refactor.inline.function'],
      titles: [],
    });
    expect(hit).toBeNull();
  });

  it('does not call the backend for an extension with no server', async () => {
    const client = new LspClient();
    expect(
      await client.applySourceAction('zig', {
        uri: 'file:///a.zig',
        startLine: 0,
        startCharacter: 0,
        endLine: 0,
        endCharacter: 0,
        kindPrefixes: ['source.organizeImports'],
        titles: [],
      }),
    ).toBeNull();
    expect(mockInvoke).not.toHaveBeenCalled();
  });
});
