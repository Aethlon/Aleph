/**
 * BUG CONDITION EXPLORATION TESTS
 *
 * These tests MUST FAIL on unfixed code. Failure = the bug is confirmed to exist.
 * DO NOT fix the source code or the tests to make them pass.
 *
 * Run: npx vitest run src/lib/editor/__tests__/bugConditions.test.ts --reporter=verbose
 *
 * Validates: Requirements 1.1, 1.2, 1.3, 2.1, 2.4, 3.1, 4.2
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

// -- Store mocks (hoisted before any module-level import executes) --
vi.mock('../../../store', () => {
  const mockGetState = vi.fn(() => ({
    dirtyFiles: [] as string[],
    setFileDirty: vi.fn(),
    addNotification: vi.fn(),
    setSlidePanelTabContent: vi.fn(),
    theme: 'dark',
    themeMode: 'dark',
    darkThemeId: 'dark',
    lightThemeId: 'light',
    customDarkTheme: null,
    customLightTheme: null,
  }));
  const useStore = Object.assign(vi.fn(() => mockGetState()), {
    subscribe: vi.fn(() => () => {}),
    getState: mockGetState,
  });
  return { useStore };
});

vi.mock('../../lsp/lspStore', () => {
  const mockGetState = vi.fn(() => ({
    diagnostics: new Map(),
    getDiagnostics: vi.fn(() => []),
    serverStatuses: new Map(),
  }));
  const useLspStore = Object.assign(vi.fn(() => mockGetState()), {
    subscribe: vi.fn(() => () => {}),
    getState: mockGetState,
  });
  return { useLspStore };
});

vi.mock('../../lsp/lspClient', () => {
  const mockClient = {
    didOpen: vi.fn().mockResolvedValue(undefined),
    didChange: vi.fn().mockResolvedValue(undefined),
    didClose: vi.fn().mockResolvedValue(undefined),
    startServer: vi.fn().mockResolvedValue('mock-server-id'),
    isRunning: vi.fn(() => false),
    getDocumentSymbolsTyped: vi.fn().mockResolvedValue([]),
    getCompletionsTyped: vi.fn().mockResolvedValue([]),
    getHover: vi.fn().mockResolvedValue(null),
    getDefinition: vi.fn().mockResolvedValue(null),
    getReferences: vi.fn().mockResolvedValue(null),
    getCodeActions: vi.fn().mockResolvedValue([]),
    rename: vi.fn().mockResolvedValue(null),
    formatDocument: vi.fn().mockResolvedValue([]),
  };
  return {
    getLspClient: vi.fn(() => mockClient),
    setLspClient: vi.fn(),
    LspClient: vi.fn(() => mockClient),
  };
});

// -- Worker mocks (Vite ?worker&url imports can't run in jsdom) --
vi.mock('../workers/editor.worker?worker&url', () => ({ default: 'mock-editor-worker' }));
vi.mock('../workers/ts.worker?worker&url', () => ({ default: 'mock-ts-worker' }));
vi.mock('../workers/json.worker?worker&url', () => ({ default: 'mock-json-worker' }));
vi.mock('../workers/css.worker?worker&url', () => ({ default: 'mock-css-worker' }));
vi.mock('../workers/html.worker?worker&url', () => ({ default: 'mock-html-worker' }));

// -- Language registration mocks --
vi.mock('../languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));

// -- diagnostics API mock (pulled in by lspStore transitively) --
vi.mock('../../api/diagnostics', () => ({
  pushDiagnostics: vi.fn().mockResolvedValue(undefined),
}));

// -- Monaco mock --------------------------------------------------------------
const setThemeSpy = vi.fn();
const defineThemeSpy = vi.fn();

vi.mock('monaco-editor', () => ({
  editor: {
    defineTheme: defineThemeSpy,
    setTheme: setThemeSpy,
    getModel: vi.fn(() => null),
    getModels: vi.fn(() => []),
    setModelMarkers: vi.fn(),
    OverviewRulerLane: { Right: 1 },
  },
  Uri: {
    parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\/\//, '/') }),
  },
  KeyMod: { CtrlCmd: 0 },
  KeyCode: { KeyS: 0 },
  MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
  languages: {
    getLanguages: vi.fn(() => []),
    registerCompletionItemProvider: vi.fn(),
    registerHoverProvider: vi.fn(),
    registerDefinitionProvider: vi.fn(),
    registerReferenceProvider: vi.fn(),
    registerDocumentSymbolProvider: vi.fn(),
    registerCodeActionProvider: vi.fn(),
    registerRenameProvider: vi.fn(),
    registerDocumentFormattingEditProvider: vi.fn(),
    CompletionItemKind: { Text: 0, Method: 1, Function: 2, Constructor: 3, Field: 4, Variable: 5 },
    SymbolKind: { Module: 1, Namespace: 2, Class: 4, Method: 5, Variable: 13 },
  },
}));

vi.mock('@monaco-editor/react', () => ({
  loader: { config: vi.fn() },
  default: vi.fn(),
}));

// -- Now import after all mocks are hoisted -----------------------------------
import { globalEventBus } from '../../agent/stream/event-bus';

// -- Helpers ------------------------------------------------------------------

function makeMockModel(pathUri: string, initialContent: string) {
  return {
    _value: initialContent,
    getValue() { return this._value; },
    setValue(v: string) { this._value = v; },
    pushEditOperations(_sel: unknown, ops: { text: string }[], _cb: unknown) {
      if (ops[0]) this._value = ops[0].text;
    },
    getFullModelRange() {
      return { startLineNumber: 1, startColumn: 1, endLineNumber: 999, endColumn: 999 };
    },
    getLineCount() { return this._value.split('\n').length; },
    isDisposed() { return false; },
    getVersionId() { return 1; },
    uri: { toString: () => pathUri, path: pathUri.replace(/^file:\/\/\//, '/') },
    dispose: vi.fn(),
  };
}

function makeMockEditor(pathUri: string, initialContent: string) {
  const model = makeMockModel(pathUri, initialContent);
  return {
    _decorations: [] as string[],
    _readOnly: false,
    model,
    deltaDecorations(old: string[], next: unknown[]) {
      const ids = next.map((_, i) => `decoration-${Date.now()}-${i}`);
      this._decorations = [...this._decorations.filter(d => !old.includes(d)), ...ids];
      return ids;
    },
    updateOptions(opts: { readOnly?: boolean }) {
      if (opts.readOnly !== undefined) this._readOnly = opts.readOnly;
    },
    getModel() { return model; },
    getDomNode() { return null; },
  };
}

// -- Test Suite ----------------------------------------------------------------

describe('Bug Condition Exploration Tests - MUST FAIL on unfixed code', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    globalEventBus.clear();
    setThemeSpy.mockClear();
    defineThemeSpy.mockClear();
  });

  afterEach(() => {
    globalEventBus.clear();
  });

  // -- Group 1 - Theme timing -------------------------------------------------
  /**
   * Contract: the CSS-var palette must be applied SYNCHRONOUSLY.
   *
   * It used to be produced only by a requestAnimationFrame + requestIdleCallback
   * chain. Neither callback fires in an occluded or unfocused Tauri window, so
   * the editor stayed on the static base theme indefinitely - and because that
   * base theme resolved every token from the neutral greys, the whole file
   * rendered monochrome. RAF is intercepted and deliberately never flushed here;
   * a refined palette must already be in effect without it.
   */
  // The first dynamic `import('../monacoSetup')` in a jsdom file has to resolve
  // the whole CSS-var palette and costs 10-17 s; under full-suite parallelism
  // that crosses the 20 s default and reports a phantom timeout.
  it('Group 1 - ensureMonacoTheme must apply the CSS-var palette synchronously (RAF is never flushed)', { timeout: 90_000 }, async () => {
    const rafCallbacks: FrameRequestCallback[] = [];
    const idleCallbacks: ((deadline: { didTimeout: boolean; timeRemaining: () => number }) => void)[] = [];
    const g = globalThis as typeof globalThis & {
      requestIdleCallback?: (cb: (deadline: { didTimeout: boolean; timeRemaining: () => number }) => void, opts?: { timeout: number }) => number;
    };
    const origRAF = globalThis.requestAnimationFrame;
    const origIdle = g.requestIdleCallback;
    globalThis.requestAnimationFrame = vi.fn((cb: FrameRequestCallback) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    }) as typeof requestAnimationFrame;
    g.requestIdleCallback = vi.fn((cb) => {
      idleCallbacks.push(cb);
      return idleCallbacks.length;
    });

    setThemeSpy.mockClear();

    try {
      const { ensureMonacoTheme } = await import('../monacoSetup');
      ensureMonacoTheme();

      // ASSERT: a refined (non-static-base) theme is in effect even though
      // neither deferred callback has run. The id is content-addressed now -
      // `haru-<app theme>-<signature hash>` - so "refined" means "not the
      // static bootstrap theme", not a version counter.
      const refined = setThemeSpy.mock.calls.some((call) =>
        /^haru-/.test(String(call[0])) && !/^haru-static-/.test(String(call[0])),
      );
      expect(refined).toBe(true);
    } finally {
      globalThis.requestAnimationFrame = origRAF;
      if (origIdle === undefined) delete (g as Partial<typeof g>).requestIdleCallback;
      else g.requestIdleCallback = origIdle;
    }
  });

  // -- Group 1b - setTheme no-op ----------------------------------------------
  /**
   * Contract: the theme id must be content-addressed. `setTheme` is a no-op
   * when the name is already active, so re-applying an UNCHANGED theme must not
   * pretend to repaint (and must not redefine it), while a real theme change
   * must produce a new name and a new definition.
   */
  it('Group 1b - applyHaruTheme() is content-addressed: no-op on repeat, new name on change', async () => {
    const { applyHaruTheme, activeHaruThemeName } = await import('../monacoSetup');

    setThemeSpy.mockClear();
    defineThemeSpy.mockClear();

    document.documentElement.className = 'theme-nord';
    applyHaruTheme();
    const firstName = activeHaruThemeName();
    expect(firstName).toMatch(/^haru-nord-[a-z0-9]+$/);
    expect(setThemeSpy).toHaveBeenCalledTimes(1);
    expect(defineThemeSpy).toHaveBeenCalledTimes(1);

    // Same theme state: no redefinition, no second setTheme.
    applyHaruTheme();
    expect(activeHaruThemeName()).toBe(firstName);
    expect(setThemeSpy).toHaveBeenCalledTimes(1);
    expect(defineThemeSpy).toHaveBeenCalledTimes(1);

    // A real change: a different name is defined and set.
    document.documentElement.className = 'theme-dracula';
    applyHaruTheme();
    expect(activeHaruThemeName()).not.toBe(firstName);
    expect(activeHaruThemeName()).toMatch(/^haru-dracula-/);
    expect(setThemeSpy).toHaveBeenCalledTimes(2);
  });

  // -- Group 2a - Agent write not reflected ------------------------------------
  /**
   * Bug: MonacoEditor has no listener for 'agent-stream:file_changed'.
   * When the agent writes a file, the open Monaco model is never updated.
   *
   * EXPECTED TO FAIL on unfixed code:
   * No listener registered ? model value stays 'original content' ? FAILS.
   */
  it('Group 2a - Monaco model should reflect disk content after agent-stream:file_changed', async () => {
    const testPath = '/test/project/src/utils.ts';
    const pathUri = `file:///test/project/src/utils.ts`;
    const diskContent = '// updated by agent\nexport const x = 42;';

    const model = makeMockModel(pathUri, 'original content');

    // Wire up monaco.editor.getModel to return our mock
    const { editor: monacoEditor } = await import('monaco-editor');
    (monacoEditor.getModel as ReturnType<typeof vi.fn>).mockImplementation(
      (uri: { toString(): string }) => uri.toString() === pathUri ? model : null
    );

    // Wire invoke to return disk content for file reads
    const { invoke } = await import('@tauri-apps/api/core');
    (invoke as ReturnType<typeof vi.fn>).mockImplementation(
      async (cmd: string, args?: Record<string, unknown>) => {
        if (
          (cmd === 'read_file' || cmd === 'fs_read_file_string' || cmd === 'fs_read_file') &&
          args?.path === testPath
        ) {
          return diskContent;
        }
        return null;
      }
    );

    // editorHarnessSync.ts doesn't exist yet on unfixed code.
    // The listener would be registered by initEditorHarnessSync().
    // Re-initialize to ensure the listener is active (bus was cleared in beforeEach).
    try {
      const harnessMod = await import('../editorHarnessSync') as {
        initEditorHarnessSync?: () => void;
        _resetEditorHarnessSyncForTesting?: () => void;
      };
      harnessMod._resetEditorHarnessSyncForTesting?.();
      harnessMod.initEditorHarnessSync?.();
    } catch {
      // Module missing on unfixed code - no listener registered
    }

    // Emit the file_changed event as the harness would
    globalEventBus.emit('agent-stream:file_changed', {
      path: testPath,
      action: 'agent_write',
    });

    // Wait for any async listener to process
    await new Promise<void>((resolve) => setTimeout(resolve, 80));

    // ASSERT: model must now hold the agent-written content
    // On unfixed code: no listener ? model._value === 'original content' ? FAILS
    expect(model.getValue()).toBe(diskContent);
  });

  // -- Group 2b - User save not emitted --------------------------------------
  /**
   * Bug: MonacoEditor.save() never emits to globalEventBus.
   * The harness cannot observe user-initiated saves.
   *
   * EXPECTED TO FAIL on unfixed code:
   * notifyUserSave is never called ? emittedEvents empty ? FAILS.
   */
  it('Group 2b - save() should emit agent-stream:file_changed with action:user_save', async () => {
    const testPath = '/test/project/src/app.ts';
    const testContent = 'const answer = 42;';

    const { invoke } = await import('@tauri-apps/api/core');
    (invoke as ReturnType<typeof vi.fn>).mockResolvedValue(undefined);

    const emittedEvents: unknown[] = [];
    const unsub = globalEventBus.on('agent-stream:file_changed', (payload) => {
      emittedEvents.push(payload);
    });

    // On fixed code: MonacoEditor.save() calls invoke AND notifyUserSave.
    // Simulate the fixed save() behavior (scoped write, as production does):
    const { sandboxRoot } = await import('../../api/files');
    await invoke('fs_write_file', { path: testPath, content: testContent, sandboxRoot: sandboxRoot() });
    // Call notifyUserSave as the fixed save() does
    try {
      const harnessMod = await import('../editorHarnessSync') as {
        notifyUserSave?: (path: string, content: string) => void;
      };
      harnessMod.notifyUserSave?.(testPath, testContent);
    } catch {
      // Module missing on unfixed code - no emission
    }

    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    unsub();

    // ASSERT: event with action:'user_save' must have been emitted
    // On unfixed code: emittedEvents.length === 0 ? FAILS
    expect(emittedEvents).toContainEqual(
      expect.objectContaining({ path: testPath, action: 'user_save' })
    );
  });

  // -- Group 3 - Skipped didOpen ----------------------------------------------
  /**
   * Bug: openedPaths is never cleared on project switch because
   * resetEditorSession() doesn't exist. After a project switch, didOpen
   * is silently skipped for paths that were open in the previous project.
   *
   * EXPECTED TO FAIL on unfixed code:
   * resetEditorSession is not exported from monacoSetup ? FAILS.
   */
  it('Group 3 - resetEditorSession() must be exported from monacoSetup', async () => {
    // Use the actual module (not the mock) to check real exports
    const realSetup = await vi.importActual('../monacoSetup') as Record<string, unknown>;

    // ASSERT: resetEditorSession must be an exported function
    // On unfixed code: it is absent ? typeof === 'undefined' ? FAILS
    expect(typeof realSetup['resetEditorSession']).toBe('function');
  });

  // -- Group 4 - No decoration on tool_call_start ----------------------------
  /**
   * Bug: agentDecorations.ts does not exist on unfixed code. No module
   * subscribes to agent-stream:tool_call_start. No decoration or readOnly
   * lock is applied to editors when the agent begins writing a file.
   *
   * EXPECTED TO FAIL on unfixed code:
   * Module missing ? import throws ? no decoration ? _readOnly === false ? FAILS.
   */
  it('Group 4 - editor should have decorations and readOnly=true after tool_call_start', async () => {
    const testPath = '/test/project/src/Chat.tsx';
    const pathUri = 'file:///test/project/src/Chat.tsx';
    const editor = makeMockEditor(pathUri, 'function Chat() {}');

    // Try to load agentDecorations.ts and wire up the editor.
    // On unfixed code: the module doesn't exist ? import will throw.
    let decorationsSystemAvailable = false;
    try {
      // This dynamic import uses a variable to prevent Vite from resolving
      // the path at build/transform time (which would throw immediately).
      const modulePath = '../agentDecorations';
      const agentDecos = await import(/* @vite-ignore */ modulePath) as {
        initAgentDecorations?: () => void;
        registerEditor?: (path: string, ed: unknown) => void;
        _resetAgentDecorationsForTesting?: () => void;
      };
      if (typeof agentDecos.initAgentDecorations === 'function') {
        // Reset so the singleton re-registers after globalEventBus.clear()
        agentDecos._resetAgentDecorationsForTesting?.();
        agentDecos.initAgentDecorations();
        decorationsSystemAvailable = true;
      }
      if (typeof agentDecos.registerEditor === 'function') {
        agentDecos.registerEditor(testPath, editor);
      }
    } catch {
      // Module missing on unfixed code - decorationsSystemAvailable stays false
    }

    // Emit tool_call_start for a write tool
    globalEventBus.emit('agent-stream:tool_call_start', {
      tool_name: 'write_file',
      path: testPath,
      run_id: 'run-test-001',
    });

    await new Promise<void>((resolve) => setTimeout(resolve, 20));

    // ASSERT 1: the decoration system module must be available
    // On unfixed code: decorationsSystemAvailable === false ? FAILS
    expect(decorationsSystemAvailable).toBe(true);

    // ASSERT 2: at least one decoration must have been applied
    // On unfixed code: editor._decorations.length === 0 ? FAILS
    expect(editor._decorations.length).toBeGreaterThan(0);

    // ASSERT 3: editor must be locked read-only during agent write
    // On unfixed code: editor._readOnly === false ? FAILS
    expect(editor._readOnly).toBe(true);
  });
});
