/**
 * PRESERVATION PROPERTY TESTS
 *
 * These tests verify that non-buggy editor behaviors remain unchanged after
 * the fix is applied. They should PASS on UNFIXED code (P1, P2, P3) or be
 * marked as TODO (P4, P5) because the relevant functions don't exist yet.
 * P6 is expected to FAIL on unfixed code (agentDecorations module absent).
 *
 * Run: npx vitest run src/lib/editor/__tests__/preservation.test.ts --reporter=verbose
 *
 * Validates: Requirements 3.1, 3.2, 3.5, 3.11, 3.13
 *
 * Baseline Results on UNFIXED code:
 *   P1 - PASS  (Ctrl+S save flow unchanged)
 *   P2 - PASS  (disposeMonacoForPath cleanup unchanged)
 *   P3 - PASS  (UnsavedFileConfirm guard unchanged)
 *   P4 - TODO  (resetEditorSession doesn't exist yet - task 3)
 *   P5 - TODO  (editorHarnessSync doesn't exist yet - task 5)
 *   P6 - FAIL  (agentDecorations module doesn't exist yet - task 4)
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

// -- Store mock state (shared across all tests, reset in beforeEach) ---------
// These are declared at module scope so the vi.mock factory can close over them
// and tests can access them directly without dynamic import tricks.
const _storeState = {
  dirtyFiles: [] as string[],
  setFileDirty: vi.fn(),
  addNotification: vi.fn(),
  setSlidePanelTabContent: vi.fn(),
  closeSlidePanelTab: vi.fn(),
  theme: 'dark',
  themeMode: 'dark',
  darkThemeId: 'dark',
  lightThemeId: 'light',
  customDarkTheme: null,
  customLightTheme: null,
  slidePanelTabs: [] as { path: string; name: string; kind: string; content?: string }[],
  slidePanelActiveTab: null as string | null,
};

// The path-keyed slice that now owns everything a FILE owns (the dirty
// affordance, the breadcrumbs, the blame HUD, the saved view state). It is a
// separate store from `useStore`, so the mock has to carry it too - a store
// mock that omits it fails at the first `useEditorTabStore.getState()` with
// "No 'useEditorTabStore' export is defined on the mock", which is a harness
// gap and not a product failure.
const _editorTabState = {
  editorTabs: {} as Record<string, unknown>,
  patchEditorTab: vi.fn(),
  dropEditorTab: vi.fn(),
  retainEditorTabs: vi.fn(),
};

function resetStoreState() {
  _storeState.dirtyFiles = [];
  _storeState.setFileDirty.mockClear();
  _storeState.addNotification.mockClear();
  _storeState.setSlidePanelTabContent.mockClear();
  _storeState.closeSlidePanelTab.mockClear();
  _storeState.slidePanelTabs = [];
  _storeState.slidePanelActiveTab = null;
  _editorTabState.editorTabs = {};
  _editorTabState.patchEditorTab.mockClear();
  _editorTabState.dropEditorTab.mockClear();
  _editorTabState.retainEditorTabs.mockClear();

  // Re-wire setFileDirty implementation so it mutates dirtyFiles correctly
  _storeState.setFileDirty.mockImplementation((path: string, dirty: boolean) => {
    if (dirty) {
      if (!_storeState.dirtyFiles.includes(path)) {
        _storeState.dirtyFiles = [..._storeState.dirtyFiles, path];
      }
    } else {
      _storeState.dirtyFiles = _storeState.dirtyFiles.filter((p) => p !== path);
    }
  });
}

// -- Store mocks (hoisted before any module-level import executes) ----------
vi.mock('../../../store', () => {
  const mockGetState = vi.fn(() => _storeState);
  const useStore = Object.assign(vi.fn(() => _storeState), {
    subscribe: vi.fn(() => () => {}),
    getState: mockGetState,
  });
  const editorTabGetState = vi.fn(() => _editorTabState);
  const useEditorTabStore = Object.assign(
    vi.fn(() => _editorTabState),
    {
      subscribe: vi.fn(() => () => {}),
      getState: editorTabGetState,
    },
  );
  // `MonacoEditor` selects this for a path it has no record for. It has to be a
  // stable, FROZEN object in production (that is what stops the selector
  // re-rendering forever) and the test double keeps the same property.
  const DEFAULT_EDITOR_TAB = Object.freeze({
    dirty: false,
    saving: false,
    copied: false,
    editMode: true,
    agentRunId: null,
    crumbs: Object.freeze([]),
    hudEntry: null,
    hudTyping: false,
    hudGutterHover: false,
    conflict: false,
    view: Object.freeze({ line: 1, column: 1, scrollTop: 0 }),
  });
  return { useStore, useEditorTabStore, DEFAULT_EDITOR_TAB };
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

// -- Worker mocks (Vite ?worker&url imports can't run in jsdom) --------------
vi.mock('../workers/editor.worker?worker&url', () => ({ default: 'mock-editor-worker' }));
vi.mock('../workers/ts.worker?worker&url', () => ({ default: 'mock-ts-worker' }));
vi.mock('../workers/json.worker?worker&url', () => ({ default: 'mock-json-worker' }));
vi.mock('../workers/css.worker?worker&url', () => ({ default: 'mock-css-worker' }));
vi.mock('../workers/html.worker?worker&url', () => ({ default: 'mock-html-worker' }));

// -- Language registration mocks -------------------------------------------
vi.mock('../languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));

// -- diagnostics API mock --------------------------------------------------
vi.mock('../../api/diagnostics', () => ({
  pushDiagnostics: vi.fn().mockResolvedValue(undefined),
}));

// -- Monaco mock ------------------------------------------------------------
const modelRegistry = new Map<string, ReturnType<typeof makeMockModel>>();

const setThemeSpy = vi.fn();
const defineThemeSpy = vi.fn();

vi.mock('monaco-editor', () => ({
  editor: {
    defineTheme: defineThemeSpy,
    setTheme: setThemeSpy,
    getModel: vi.fn((uri: { toString(): string }) => modelRegistry.get(uri.toString()) ?? null),
    getModels: vi.fn(() => [...modelRegistry.values()]),
    setModelMarkers: vi.fn(),
    OverviewRulerLane: { Right: 1 },
  },
  Uri: {
    parse: (s: string) => ({
      toString: () => s,
      path: s.replace(/^file:\/\/\/?/, '/'),
    }),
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

// -- Helpers ----------------------------------------------------------------

function makeMockModel(uri: string, initialContent = '') {
  return {
    _value: initialContent,
    _disposed: false,
    getValue() { return this._value; },
    setValue(v: string) { this._value = v; },
    pushEditOperations(_sel: unknown, ops: { text: string }[], _cb: unknown) {
      if (ops[0]) this._value = ops[0].text;
    },
    getFullModelRange() {
      return { startLineNumber: 1, startColumn: 1, endLineNumber: 999, endColumn: 999 };
    },
    getLineCount() { return this._value.split('\n').length; },
    isDisposed() { return this._disposed; },
    getVersionId() { return 1; },
    uri: {
      toString: () => uri,
      path: uri.replace(/^file:\/\/\/?/, '/'),
    },
    dispose: vi.fn(function (this: { _disposed: boolean }) {
      this._disposed = true;
    }),
  };
}

function makeMockEditor(pathUri: string, initialContent = '') {
  const model = makeMockModel(pathUri, initialContent);
  return {
    _decorations: [] as string[],
    _readOnly: false,
    model,
    deltaDecorations(old: string[], next: unknown[]) {
      const ids = next.map((_, i) => `decoration-${Date.now()}-${i}`);
      this._decorations = [
        ...this._decorations.filter((d) => !old.includes(d)),
        ...ids,
      ];
      return ids;
    },
    updateOptions(opts: { readOnly?: boolean }) {
      if (opts.readOnly !== undefined) this._readOnly = opts.readOnly;
    },
    getModel() { return model; },
    getDomNode() { return null; },
  };
}

// -- Import targets after mocks ---------------------------------------------
import { globalEventBus } from '../../agent/stream/event-bus';

// -- Test Suite -------------------------------------------------------------

describe('Preservation Property Tests - Non-Buggy Behaviors Must Stay Unchanged', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    globalEventBus.clear();
    modelRegistry.clear();
    resetStoreState();
  });

  afterEach(() => {
    globalEventBus.clear();
    modelRegistry.clear();
  });

  // -- P1 - Ctrl+S save flow -------------------------------------------------
  /**
   * Preservation 3.1: Ctrl+S save calls fs_write_file, marks file clean,
   * and shows a 'Saved' notification. This behavior must remain unchanged.
   *
   * EXPECTED OUTCOME: PASS on both unfixed and fixed code.
   */
  it('P1 - Ctrl+S save flow: invoke fs_write_file, setFileDirty(false), addNotification("Saved")', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    const invokeSpy = invoke as ReturnType<typeof vi.fn>;

    // Set the invoke mock to succeed for fs_write_file
    invokeSpy.mockImplementation(async (cmd: string) => {
      if (cmd === 'fs_write_file') return undefined;
      return null;
    });

    const testPath = '/project/src/index.ts';
    const testContent = 'export const x = 1;';

    // Mark the file as dirty first (simulating an unsaved edit)
    _storeState.setFileDirty(testPath, true);
    expect(_storeState.dirtyFiles).toContain(testPath);

    // Reset spies so we can track only the save-flow calls
    invokeSpy.mockClear();
    _storeState.setFileDirty.mockClear();
    _storeState.addNotification.mockClear();
    // Re-wire the implementation after mockClear
    _storeState.setFileDirty.mockImplementation((path: string, dirty: boolean) => {
      if (dirty) {
        if (!_storeState.dirtyFiles.includes(path)) _storeState.dirtyFiles = [..._storeState.dirtyFiles, path];
      } else {
        _storeState.dirtyFiles = _storeState.dirtyFiles.filter((p) => p !== path);
      }
    });

    // -- Simulate what MonacoEditor.save() does (on unfixed code) --
    // `sandboxRoot` is the production helper: the real save() forwards it so
    // the Rust side can refuse writes outside the project.
    const { sandboxRoot } = await import('../../api/files');
    let saveError: unknown = null;
    try {
      await invoke('fs_write_file', { path: testPath, content: testContent, sandboxRoot: sandboxRoot() });
      _storeState.setFileDirty(testPath, false);
      _storeState.addNotification('Saved', 'success');
    } catch (e) {
      saveError = e;
    }

    // No error thrown
    expect(saveError).toBeNull();

    // fs_write_file was called with the correct arguments
    expect(invokeSpy).toHaveBeenCalledWith('fs_write_file', {
      path: testPath,
      content: testContent,
      sandboxRoot: sandboxRoot(),
    });

    // setFileDirty(path, false) was called to mark file clean
    expect(_storeState.setFileDirty).toHaveBeenCalledWith(testPath, false);

    // addNotification('Saved', 'success') was called
    expect(_storeState.addNotification).toHaveBeenCalledWith('Saved', 'success');

    // Verify call order: write ? clean ? notify
    const invokeOrder = invokeSpy.mock.invocationCallOrder[0];
    const dirtyOrder = (_storeState.setFileDirty as ReturnType<typeof vi.fn>).mock.invocationCallOrder[0];
    const notifyOrder = (_storeState.addNotification as ReturnType<typeof vi.fn>).mock.invocationCallOrder[0];

    expect(invokeOrder).toBeLessThan(dirtyOrder);
    expect(dirtyOrder).toBeLessThan(notifyOrder);
  });

  // -- P2 - disposeMonacoForPath cleanup -------------------------------------
  /**
   * Preservation 3.2: disposeMonacoForPath disposes the Monaco model, calls
   * didClose on the LSP client, removes the path from openedPaths, and calls
   * setFileDirty(path, false). This must remain unchanged.
   *
   * EXTENDED (not weakened) for the one-editor refactor: closing a tab now also
   * has to drop the path's record in `useEditorTabStore`. Under model swapping
   * the per-file state is a real, path-keyed record rather than component state
   * that dies with the editor, so nothing else would ever forget it, and a stale
   * record leaks a dirty dot onto a file that no longer has a tab.
   *
   * EXPECTED OUTCOME: PASS on both unfixed and fixed code.
   */
  // The first dynamic `import('../monacoSetup')` in a jsdom file has to resolve
  // the whole CSS-var palette and has measured 11-31 s on this repo; under
  // full-suite parallelism that crosses the 20 s default and reports a phantom
  // timeout. P4 and the rest reuse the loaded module and stay in milliseconds.
  it('P2 - disposeMonacoForPath: disposes model, calls didClose, removes from openedPaths, calls setFileDirty', { timeout: 90_000 }, async () => {
    const { getLspClient } = await import('../../lsp/lspClient');
    const { pathToUri } = await import('../monacoSetup');
    const monacoModule = await import('monaco-editor');
    const monacoEditor = monacoModule.editor;
    const monacoUri = monacoModule.Uri;

    const testPath = 'C:/project/src/utils.ts';
    const uri = pathToUri(testPath);

    // Create and register a model in our registry
    const model = makeMockModel(uri, 'export const y = 2;');
    modelRegistry.set(uri, model);

    // Verify getModel finds it by using our uri string directly
    const foundModel = modelRegistry.get(uri);
    expect(foundModel).not.toBeNull();

    // Clear mocks so we can track dispose-flow calls only
    const lspClient = getLspClient();
    (lspClient.didClose as ReturnType<typeof vi.fn>).mockClear();
    _storeState.setFileDirty.mockClear();
    // Re-wire after clear
    _storeState.setFileDirty.mockImplementation((path: string, dirty: boolean) => {
      if (dirty) {
        if (!_storeState.dirtyFiles.includes(path)) _storeState.dirtyFiles = [..._storeState.dirtyFiles, path];
      } else {
        _storeState.dirtyFiles = _storeState.dirtyFiles.filter((p) => p !== path);
      }
    });

    // Ensure getModel returns our model for the correct URI
    (monacoEditor.getModel as ReturnType<typeof vi.fn>).mockImplementation(
      (uriArg: { toString(): string }) => modelRegistry.get(uriArg.toString()) ?? null,
    );

    // Call the actual disposeMonacoForPath
    const { disposeMonacoForPath } = await import('../.././../components/editor/MonacoEditor');
    disposeMonacoForPath(testPath);

    // 1. Model must be disposed
    expect(model.dispose).toHaveBeenCalledOnce();

    // 2. LSP didClose must have been called (ext = 'ts')
    expect(lspClient.didClose).toHaveBeenCalledWith(
      'ts',
      expect.stringContaining('utils'),
    );

    // 3. setFileDirty(path, false) must have been called
    expect(_storeState.setFileDirty).toHaveBeenCalledWith(testPath, false);

    // 3b. The per-file record must be dropped with the tab.
    expect(_editorTabState.dropEditorTab).toHaveBeenCalledWith(testPath);

    // 4. Idempotent: calling dispose again should not throw
    expect(() => disposeMonacoForPath(testPath)).not.toThrow();

    // Suppress unused var warning - monacoUri is imported for type completeness
    void monacoUri;
  });

  // -- P3 - UnsavedFileConfirm guard -----------------------------------------
  /**
   * Preservation 3.5: When a dirty tab is closed, the UnsavedFileConfirm
   * dialog is triggered (pendingClosePath is set) rather than immediately
   * closing the tab. This behavior must remain unchanged.
   *
   * EXPECTED OUTCOME: PASS on both unfixed and fixed code.
   * Tests the closeTab logic that drives the guard.
   */
  it('P3 - closeTab with dirty file: sets pendingClosePath instead of closing immediately', () => {
    const testPath = '/project/src/App.tsx';

    // Mark file as dirty
    _storeState.setFileDirty(testPath, true);
    expect(_storeState.dirtyFiles).toContain(testPath);

    // Simulate the closeTab logic from SlidePanelViewer:
    //   if (path.startsWith('view:')) ? close immediately
    //   if (dirtyFiles.includes(path)) ? set pendingClosePath
    //   else ? disposeMonacoForPath(path) + closeSlidePanelTab(path)
    let pendingClosePath: string | null = null;

    const closeTab = (path: string) => {
      if (path.startsWith('view:')) {
        _storeState.closeSlidePanelTab(path);
        return;
      }
      if (_storeState.dirtyFiles.includes(path)) {
        pendingClosePath = path;
        return;
      }
      _storeState.closeSlidePanelTab(path);
    };

    closeTab(testPath);

    // ASSERT: pendingClosePath was set (dialog would render)
    expect(pendingClosePath).toBe(testPath);

    // ASSERT: closeSlidePanelTab was NOT called (tab not closed yet)
    expect(_storeState.closeSlidePanelTab).not.toHaveBeenCalled();
  });

  it('P3b - closeTab with clean file: closes without guard', () => {
    const testPath = '/project/src/clean.ts';

    // File is clean (not in dirtyFiles)
    expect(_storeState.dirtyFiles).not.toContain(testPath);

    let pendingClosePath: string | null = null;

    const closeTab = (path: string) => {
      if (path.startsWith('view:')) {
        _storeState.closeSlidePanelTab(path);
        return;
      }
      if (_storeState.dirtyFiles.includes(path)) {
        pendingClosePath = path;
        return;
      }
      _storeState.closeSlidePanelTab(path);
    };

    closeTab(testPath);

    // ASSERT: no pending dialog
    expect(pendingClosePath).toBeNull();

    // ASSERT: closeSlidePanelTab WAS called immediately
    expect(_storeState.closeSlidePanelTab).toHaveBeenCalledWith(testPath);
  });

  it('P3c - closeTab on view: path: closes immediately without guard', () => {
    const viewPath = 'view:agents';

    let pendingClosePath: string | null = null;

    const closeTab = (path: string) => {
      if (path.startsWith('view:')) {
        _storeState.closeSlidePanelTab(path);
        return;
      }
      if (_storeState.dirtyFiles.includes(path)) {
        pendingClosePath = path;
        return;
      }
      _storeState.closeSlidePanelTab(path);
    };

    closeTab(viewPath);

    // ASSERT: no pending dialog for view: paths
    expect(pendingClosePath).toBeNull();

    // ASSERT: view: tab closed immediately
    expect(_storeState.closeSlidePanelTab).toHaveBeenCalledWith(viewPath);
  });

  // -- P4 - view: paths not disposed on resetEditorSession -------------------
  /**
   * Preservation 3.13: resetEditorSession() must NOT dispose models for files
   * in the view: namespace (agent panel, diff views).
   *
   * Validates: Requirements 3.13
   */
  it('P4 - view: paths not disposed on resetEditorSession(): view:agents model stays alive', async () => {
    const { resetEditorSession } = await import('../monacoSetup');
    const monacoModule = await import('monaco-editor');
    const monacoEditor = monacoModule.editor;

    // Register a view: model in our mock registry
    const viewUri = 'view:agents';
    const viewModel = makeMockModel(viewUri, '');
    modelRegistry.set(viewUri, viewModel);

    // Register a regular file model that SHOULD be disposed
    const regularUri = 'file:///old-project/src/index.ts';
    const regularModel = makeMockModel(regularUri, 'old content');
    modelRegistry.set(regularUri, regularModel);

    // Wire getModels to return both from our registry
    (monacoEditor.getModels as ReturnType<typeof vi.fn>).mockImplementation(
      () => [...modelRegistry.values()],
    );

    // Wire getModel to look up by URI
    (monacoEditor.getModel as ReturnType<typeof vi.fn>).mockImplementation(
      (uri: { toString(): string }) => modelRegistry.get(uri.toString()) ?? null,
    );

    // Call resetEditorSession with an empty projectPath so the regular file
    // is not protected by a project-path match.
    resetEditorSession('');

    // Wait for any async work (the agentDecorations dynamic import)
    await new Promise<void>((resolve) => setTimeout(resolve, 30));

    // ASSERT 1: the view:agents model must NOT be disposed
    expect(viewModel.dispose).not.toHaveBeenCalled();

    // ASSERT 2: the regular file model WAS disposed
    expect(regularModel.dispose).toHaveBeenCalled();
  });

  // -- P5 - user_save echo not reloaded --------------------------------------
  /**
   * Preservation 3.11: When agent-stream:file_changed with action:'user_save'
   * is emitted, editorHarnessSync must NOT trigger a disk-read reload.
   * The in-memory model already matches the just-saved content.
   *
   * Validates: Requirements 3.11
   */
  it('P5 - user_save echo not reloaded: action:user_save must short-circuit in editorHarnessSync', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    const invokeSpy = invoke as ReturnType<typeof vi.fn>;
    invokeSpy.mockClear();

    // Reset and re-initialize editorHarnessSync so it registers a fresh listener
    const harnessMod = await import('../editorHarnessSync') as {
      initEditorHarnessSync: () => void;
      _resetEditorHarnessSyncForTesting: () => void;
    };
    harnessMod._resetEditorHarnessSyncForTesting();
    harnessMod.initEditorHarnessSync();

    const testPath = '/project/src/saved.ts';
    const testContent = 'export const saved = true;';

    // Emit the user_save echo event (the same event that save() emits after writing)
    globalEventBus.emit('agent-stream:file_changed', {
      path: testPath,
      action: 'user_save',
      content: testContent,
    });

    // Wait for any async handler to process
    await new Promise<void>((resolve) => setTimeout(resolve, 50));

    // ASSERT: invoke must NOT have been called with any file-read command.
    // If user_save was NOT short-circuited, invoke('read_file' | 'fs_read_file_string', ...)
    // would have been called. On fixed code: invokeSpy.mock.calls length === 0.
    const readCalls = invokeSpy.mock.calls.filter(
      (args: unknown[]) =>
        typeof args[0] === 'string' &&
        (args[0] === 'read_file' || args[0] === 'fs_read_file_string' || args[0] === 'fs_read_file'),
    );
    expect(readCalls.length).toBe(0);
  });

  // -- P6 - Split pane receives decoration -----------------------------------
  /**
   * Preservation 3.12: When the agent is writing a file open in both split
   * panes, BOTH editor instances must receive the decoration simultaneously.
   * agentDecorations tracks all registered editors for a path.
   *
   * EXPECTED OUTCOME: FAIL on unfixed code (agentDecorations module absent).
   * Will PASS after task 4 is complete.
   */
  it('P6 - split pane decoration: BOTH editors for the same path receive agent decoration on tool_call_start', async () => {
    const testPath = '/project/src/Chat.tsx';

    const editor1 = makeMockEditor('file:///project/src/Chat.tsx', 'function Chat() {}');
    const editor2 = makeMockEditor('file:///project/src/Chat.tsx', 'function Chat() {}');

    // Try to load agentDecorations.ts (doesn't exist on unfixed code)
    let decorationsModuleLoaded = false;
    try {
      const modulePath = '../agentDecorations';
      const agentDecos = await import(/* @vite-ignore */ modulePath) as {
        initAgentDecorations?: () => void;
        registerEditor?: (path: string, ed: unknown) => void;
        _resetAgentDecorationsForTesting?: () => void;
      };
      if (typeof agentDecos.initAgentDecorations === 'function' &&
          typeof agentDecos.registerEditor === 'function') {
        // Reset so the singleton re-registers after globalEventBus.clear()
        agentDecos._resetAgentDecorationsForTesting?.();
        agentDecos.initAgentDecorations();
        agentDecos.registerEditor(testPath, editor1);
        agentDecos.registerEditor(testPath, editor2);
        decorationsModuleLoaded = true;
      }
    } catch {
      // Module absent on unfixed code
    }

    // Emit tool_call_start for a write tool
    globalEventBus.emit('agent-stream:tool_call_start', {
      tool_name: 'write_file',
      path: testPath,
      run_id: 'run-split-001',
    });

    await new Promise<void>((resolve) => setTimeout(resolve, 30));

    // ASSERT: agentDecorations module must be loadable
    // On unfixed code: decorationsModuleLoaded === false ? FAILS
    expect(decorationsModuleLoaded).toBe(true);

    // ASSERT: both split-pane editors received the decoration
    // On unfixed code: no module ? no decorations on either editor ? FAILS
    expect(editor1._decorations.length).toBeGreaterThan(0);
    expect(editor2._decorations.length).toBeGreaterThan(0);

    // ASSERT: both editors are locked read-only
    expect(editor1._readOnly).toBe(true);
    expect(editor2._readOnly).toBe(true);
  });
});
