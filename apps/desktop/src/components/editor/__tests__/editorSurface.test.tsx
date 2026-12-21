/**
 * The editor surface must pass its configurable options to monaco for real.
 *
 * Two regressions this guards:
 *  1. A settings toggle that writes a persisted value nothing reads. The old
 *     MonacoEditor hardcoded fontSize / tabSize / wordWrap / minimap /
 *     stickyScroll, so the store was write-only.
 *  2. A save that clears the dirty marker on failure. The dirty dot is the only
 *     signal the unsaved-work window guard and the close guard read.
 *
 * `@monaco-editor/react` is replaced with a stand-in that mirrors the real
 * library's contract — `editor.create(container, { model, automaticLayout,
 * ...options })` at mount and `editor.updateOptions(options)` on every new
 * options identity - so the assertions are about what monaco actually receives.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { invoke } from '@tauri-apps/api/core';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import { useEditorSettings, EDITOR_SETTINGS_DEFAULTS } from '../../../lib/editor/editorSettings';
import { gitDiff } from '../../../lib/api/git';
import { readFile } from '../../../lib/api/files';
import { applyAgentLock, clearAgentLock, _resetAgentDecorationsForTesting } from '../../../lib/editor/agentDecorations';

// -- Monaco doubles --------------------------------------------------------
// `vi.hoisted` is hoisted above EVERY import, so this object already exists by
// the time a `vi.mock` factory that closes over it runs. The factory MUST stay
// SYNCHRONOUS: making it `async` (the factory needs `await import('react')`)
// turns it into a promise, `const h = await hPromise` sits in the module body,
// and the body runs after the static `import MonacoEditor from '../MonacoEditor'`
// at the bottom of this file - which is what pulls `@monaco-editor/react`, and
// through it `monaco-editor`, and so evaluates `monaco-editor`'s factory while
// `h` is still in the temporal dead zone. Hence: no `await` in here, and React
// handed in from the body via `setReact` below.
const h = vi.hoisted(() => {
  const models = new Map<string, unknown>();
  const editors: unknown[] = [];
  /** The order in which the <Editor> stand-in was bound to a path: the mount,
   *  then every `path` change. No repeats, so it doubles as the mount log. */
  const editorPaths: string[] = [];

  const makeModel = (uri: string, languageId = 'typescript') => {
    const contentListeners: (() => void)[] = [];
    const disposeListeners: (() => void)[] = [];
    let disposed = false;
    return {
      _value: '',
      /** Every value this model was SEEDED with after creation. monaco's
       *  `createModel(value, …)` takes the text as an argument, so a
       *  legitimately created model records nothing here - only an explicit
       *  `setValue` does. That is what makes "the swap did not re-seed the
       *  buffer" a real assertion rather than a tautology. */
      setValueCalls: [] as string[],
      uri: { toString: () => uri, path: uri.replace(/^file:\/\//, '/') },
      getValue() { return this._value; },
      setValue(v: string) { this.setValueCalls.push(v); this._value = v; for (const cb of contentListeners) cb(); },
      getLineCount() { return this._value.split('\n').length; },
      getMaxColumn() { return 200; },
      // Line-aware, like the real model: selection maths (whole-line spans)
      // compares columns against the actual line length, so a constant would
      // make every line look infinitely long.
      getLineMaxColumn(lineNumber?: number) {
        const lines = this._value.split('\n');
        return (lines[(lineNumber ?? 1) - 1] ?? '').length + 1;
      },
      getVersionId() { return 1; },
      isDisposed() { return disposed; },
      getLanguageId() { return languageId; },
      getFullModelRange() {
        return { startLineNumber: 1, startColumn: 1, endLineNumber: 999, endColumn: 1 };
      },
      getValueInRange() { return this._value; },
      getOffsetAt() { return 0; },
      getPositionAt() { return { lineNumber: 1, column: 1 }; },
      /** The word at a position. `word` is settable because "the symbol under the
       *  caret" is a real input to the references flow, and a hardcoded 'x' would
       *  make every such assertion pass for the wrong reason. */
      _word: 'x',
      getWordUntilPosition() { return { word: this._word, startColumn: 1, endColumn: this._word.length + 1 }; },
      onDidChangeContent: (cb: () => void) => {
        contentListeners.push(cb);
        return {
          dispose: () => {
            const i = contentListeners.indexOf(cb);
            if (i >= 0) contentListeners.splice(i, 1);
          },
        };
      },
      /** A real `ITextModel` method: `monacoSetup` drops its per-URI caches from
       *  here, so a double without it turns a provider registration into a throw
       *  the first time a language is seen. */
      onWillDispose: (cb: () => void) => {
        disposeListeners.push(cb);
        return { dispose: () => { const i = disposeListeners.indexOf(cb); if (i >= 0) disposeListeners.splice(i, 1); } };
      },
      /** monaco requires a string here, so a double that accepts anything else
       *  is inventing a state the real model cannot be in - and it turns a
       *  mis-stubbed `invoke('read_file')` into a phantom corrupt-buffer bug
       *  several layers away from its cause. */
      pushEditOperations(_sel: unknown, ops: { text: string }[]) {
        if (ops[0] && typeof ops[0].text === 'string') {
          this.setValueCalls.push(ops[0].text);
          this._value = ops[0].text;
        }
        return null;
      },
      pushStackElement() {},
      popStackElement() {},
      dispose() {
        disposed = true;
        for (const cb of disposeListeners) cb();
        models.delete(uri);
      },
    };
  };

  type MockModel = ReturnType<typeof makeModel>;

  /** Seeds a model the way monaco's own registry does: the text is a
   *  constructor argument, never a `setValue`. */
  const createModel = (value: string, languageId: string, uri: string): MockModel => {
    const m = makeModel(uri, languageId);
    m._value = value;
    models.set(uri, m);
    return m;
  };

  // -- Font-metric model ------------------------------------------------------
  // monaco's real contract, which the collapsed-view report turns on:
  // `remeasureFonts()` re-reads the metrics from the LIVE host and caches
  // them, and `layout()` never touches them. So a 0x0 host re-measures to
  // nothing no matter how many times it is asked, and only a re-measure that
  // happens while the host has a real box can put the numbers back. Modelling
  // that is what lets a test tell "the surface re-measured" apart from "the
  // surface merely re-laid-out", which is the whole difference between the two.
  const CONFIGURED_LINE_HEIGHT = 21;
  const fontMetrics = { lineHeight: 0, reads: 0 };
  const hostHasBox = (): boolean => {
    const host = document.querySelector('[data-testid="monaco-host"]')?.parentElement ?? null;
    return !!host && host.clientWidth > 0 && host.clientHeight > 0;
  };
  const remeasureFontsImpl = () => {
    fontMetrics.lineHeight = hostHasBox() ? CONFIGURED_LINE_HEIGHT : 0;
    fontMetrics.reads += 1;
  };

  const makeEditor = (model: MockModel) => {
    const commands = new Map<number, () => void>();
    const changeListeners: (() => void)[] = [];
    // Actions this editor has been asked for, by id. See `getAction` below.
    const actions = new Map<string, { id: string; run: ReturnType<typeof vi.fn>; isSupported: ReturnType<typeof vi.fn> }>();
    const focusListeners: (() => void)[] = [];
    const contextMenuListeners: ((e: unknown) => void)[] = [];
    const cursorListeners: ((e: unknown) => void)[] = [];
    const scrollListeners: ((e: unknown) => void)[] = [];
    const modelChangeListeners: ((e: { oldModel: unknown; newModel: unknown }) => void)[] = [];
    const mouseMoveListeners: ((e: unknown) => void)[] = [];
    const mouseDownListeners: ((e: unknown) => void)[] = [];
    const cursorSelectionListeners: ((e: unknown) => void)[] = [];
    // Real selection state, so setSelection → onDidChangeCursorSelection → the
    // surface's decoration sync runs the way it does under Monaco core. Until
    // a test sets one, the seam stays at its old shape (null / []), which the
    // surface already handles.
    type SelRange = { startLineNumber: number; startColumn: number; endLineNumber: number; endColumn: number };
    let selections: SelRange[] = [];
    const pickRange = (r: SelRange): SelRange => ({
      startLineNumber: r.startLineNumber,
      startColumn: r.startColumn,
      endLineNumber: r.endLineNumber,
      endColumn: r.endColumn,
    });
    const asSelection = (r: SelRange) => ({
      ...r,
      isEmpty: () => r.startLineNumber === r.endLineNumber && r.startColumn === r.endColumn,
      getStartPosition: () => ({ lineNumber: r.startLineNumber, column: r.startColumn }),
      getEndPosition: () => ({ lineNumber: r.endLineNumber, column: r.endColumn }),
    });
    const fireCursorSelection = () => {
      const primary = selections[0] ? asSelection(selections[0]) : null;
      for (const cb of cursorSelectionListeners) {
        cb({ selection: primary, secondarySelections: selections.slice(1).map(asSelection) });
      }
    };
    // Real view state, so "the cursor came back" is a fact about the double
    // rather than a fact about a spy. This is the payload monaco's
    // `ICodeEditorViewState` carries: scroll offset + caret + selection.
    let position = { lineNumber: 1, column: 1 };
    let scrollTop = 0;
    // The ATTACHED model, and the only thing `dispose()` has to null - monaco
    // leaves `getModel()` returning null afterwards, and `isEditorAlive` reads
    // exactly that. It is the only thing standing between the ResizeObserver
    // callback and monaco's "Cannot read properties of undefined".
    let current: MockModel | null = model;
    return {
      commands,
      actions,
      mouseDownListeners,
      changeListeners,
      focusListeners,
      contextMenuListeners,
      cursorListeners,
      scrollListeners,
      modelChangeListeners,
      updateOptions: vi.fn(),
      getModel: () => current,
      // The model swap. monaco fires onDidChangeModel synchronously, inside
      // setModel, which is what the surface's swap handler depends on.
      setModel: vi.fn((next: MockModel) => {
        const oldModel = current;
        current = next;
        for (const cb of modelChangeListeners) cb({ oldModel, newModel: next });
      }),
      onDidChangeModel: (cb: (e: { oldModel: unknown; newModel: unknown }) => void) => {
        modelChangeListeners.push(cb);
        return {
          dispose: () => {
            const i = modelChangeListeners.indexOf(cb);
            if (i >= 0) modelChangeListeners.splice(i, 1);
          },
        };
      },
      getValue: () => current?.getValue() ?? '',
      getSelection: () => (selections[0] ? asSelection(selections[0]) : null),
      getSelections: () => selections.map(asSelection),
      setSelection: vi.fn((r: SelRange) => {
        selections = [pickRange(r)];
        fireCursorSelection();
      }),
      setSelections: vi.fn((rs: readonly SelRange[]) => {
        selections = rs.map(pickRange);
        fireCursorSelection();
      }),
      onDidChangeCursorSelection: (cb: (e: unknown) => void) => {
        cursorSelectionListeners.push(cb);
        return {
          dispose: () => {
            const i = cursorSelectionListeners.indexOf(cb);
            if (i >= 0) cursorSelectionListeners.splice(i, 1);
          },
        };
      },
      getPosition: () => position,
      setPosition: vi.fn((p: { lineNumber: number; column: number }) => {
        position = p;
        for (const cb of cursorListeners) cb({ position: p });
      }),
      getScrollTop: () => scrollTop,
      revealLineInCenter: () => {},
      revealPositionInCenter: () => {},
      getScrolledVisiblePosition: () => ({ top: 20, left: 20 }),
      domNode: null as HTMLElement | null,
      getDomNode() { return this.domNode; },
      getPixelRatio: () => 1,
      getLayoutInfo: () => ({ width: 0, height: 0 }),
      // Both read the cached fontInfo, exactly as monaco's own view model does
      // (viewLayout.getVerticalOffsetForLineNumber -> the accumulated default
      // line height), so they are one signal, not two.
      getTopForLineNumber: (lineNumber: number) => (lineNumber - 1) * fontMetrics.lineHeight,
      getContentHeight: () => (current?.getLineCount() ?? 0) * fontMetrics.lineHeight,
      hasTextFocus: () => false,
      focus: () => {},
      layout: vi.fn(),
      getOption: () => undefined,
      saveViewState: vi.fn(() => ({
        scrollTop,
        cursorState: [{ position: { ...position }, selection: { ...position } }],
      })),
      restoreViewState: vi.fn((s: { scrollTop?: number; cursorState?: { position?: { lineNumber: number; column: number } }[] } | null) => {
        if (!s) return;
        if (typeof s.scrollTop === 'number') scrollTop = s.scrollTop;
        const p = s.cursorState?.[0]?.position;
        if (p) position = { lineNumber: p.lineNumber, column: p.column };
      }),
      executeEdits: () => true,
      // Every collection the surface creates, in order, with the deltas it was
      // given. A decoration assertion needs to see the delta, not just that a
      // method was called.
      createDecorationsCollection: () => {
        const collection = { set: vi.fn(), clear: vi.fn(), dispose: vi.fn() };
        h.decorationCollections.push(collection);
        return collection;
      },
      onMouseDown: (cb: (e: unknown) => void) => {
        mouseDownListeners.push(cb);
        return {
          dispose: () => {
            const i = mouseDownListeners.indexOf(cb);
            if (i >= 0) mouseDownListeners.splice(i, 1);
          },
        };
      },
      onMouseMove: (cb: (e: unknown) => void) => {
        mouseMoveListeners.push(cb);
        return { dispose: () => {} };
      },
      onDidScrollChange: (cb: (e: unknown) => void) => {
        scrollListeners.push(cb);
        return { dispose: () => {} };
      },
      // A real scroll: monaco's `getScrollTop()` reads the live offset, so the
      // double updates it from the event before the listeners run. Without that
      // "the user scrolled" would be a fact about a spy rather than about the
      // editor, and every view-state assertion would read 0 forever.
      __scroll: (top: number) => {
        scrollTop = top;
        for (const cb of scrollListeners) cb({ scrollTop: top, scrollLeft: 0 });
      },
      onDidChangeCursorPosition: (cb: (e: unknown) => void) => {
        cursorListeners.push(cb);
        return { dispose: () => {} };
      },
      onDidFocusEditorText: (cb: () => void) => {
        focusListeners.push(cb);
        return { dispose: () => {} };
      },
      onDidChangeModelContent: (cb: () => void) => {
        changeListeners.push(cb);
        return { dispose: () => {} };
      },
      onContextMenu: (cb: (e: unknown) => void) => {
        contextMenuListeners.push(cb);
        return { dispose: () => {} };
      },
      addCommand: (keybinding: number, handler: () => void) => {
        commands.set(keybinding, handler);
        return 'id';
      },
      /**
       * A recorded action registry, so "the surface asked monaco to peek" is a
       * fact about a call. `isSupported()` answers false, which is this
       * harness's standing fiction: no language server provider is registered,
       * so every capability-gated menu entry reads as unavailable. Actions the
       * surface runs WITHOUT gating (F12's peek) still run, and that
       * asymmetry is the point of the two.
       */
      getAction: (id: string) => {
        let rec = actions.get(id);
        if (!rec) {
          rec = { id, run: vi.fn().mockResolvedValue(undefined), isSupported: vi.fn().mockResolvedValue(false) };
          actions.set(id, rec);
        }
        return rec;
      },
      deltaDecorations: vi.fn(() => ['deco']),
      // monaco nulls an editor's model when the editor (or its model) is
      // disposed. `isEditorAlive` reads exactly that, and it is the only thing
      // between the ResizeObserver callback and a disposed editor.
      dispose: () => { current = null; },
    };
  };

  // -- Diff-editor double ---------------------------------------------------
  // `createDiffEditor` returns a pair of editors, and the surface's liveness
  // check reads BOTH models - so the double has to null both on dispose, and to
  // report a half-disposed state as "not alive" the same way a real one does.
  const makeDiffEditor = (originalModel: MockModel, modifiedModel: MockModel) => {
    const original = makeEditor(originalModel);
    const modified = makeEditor(modifiedModel);
    const diffListeners: (() => void)[] = [];
    return {
      original,
      modified,
      getOriginalEditor: () => original,
      getModifiedEditor: () => modified,
      setModel: vi.fn((next: { original: MockModel; modified: MockModel }) => {
        original.setModel(next.original);
        modified.setModel(next.modified);
        for (const cb of diffListeners) cb();
      }),
      onDidUpdateDiff: (cb: () => void) => {
        diffListeners.push(cb);
        return { dispose: () => { const i = diffListeners.indexOf(cb); if (i >= 0) diffListeners.splice(i, 1); } };
      },
      getLayoutInfo: () => ({ width: 0, height: 0 }),
      layout: vi.fn(),
      getOption: () => undefined,
      updateOptions: vi.fn(),
      focus: () => {},
      addAction: () => ({ dispose: () => {} }),
      /** A real `dispose()` nulls BOTH models, which is what makes the next
       *  liveness check fail. */
      dispose: () => { original.dispose(); modified.dispose(); },
    };
  };

  // -- Store double ----------------------------------------------------------
  // Reactive, because SlidePanelViewer is `memo`'d with no props: switching the
  // active tab goes through the store, so a store that a test mutates without
  // telling React would leave the component frozen on the first tab and every
  // "switching tabs" assertion would be vacuous. `emit` is the notification;
  // `getSnapshot` returns a counter so useSyncExternalStore sees a change.
  const storeListeners = new Set<() => void>();
  let version = 0;
  const emit = () => {
    version += 1;
    for (const l of [...storeListeners]) l();
  };
  // React cannot be imported from inside a hoisted factory, so the store double
  // reads it through a slot the module body fills in (see `setReact`).
  let useSyncExternalStore:
    | ((subscribe: (l: () => void) => () => void, get: () => number, getServer: () => number) => number)
    | null = null;

  type Pane = { id: string; tabs: string[]; active: string | null };
  const store = {
    dirtyFiles: [] as string[],
    slidePanelActiveTab: null as string | null,
    slidePanelTabs: [] as { path: string; name: string; kind: string; content?: string }[],
    slidePanes: [] as Pane[],
    focusedPaneId: 'main',
    terminalVisible: true,
    rightPanelOpen: true,
    leftSidebarCollapsed: false,
    currentDir: 'C:/p',
    setFileDirty: vi.fn(),
    addNotification: vi.fn(),
    setSlidePanelTabContent: vi.fn(),
    setRightPanelOpen: vi.fn(),
    setTerminalVisible: vi.fn(),
    createTerminalTab: vi.fn(),
    // The action every navigation in the app funnels through: open a file in a
    // tab, then dispatch `haru:goto-line` for the position. Mocked as an
    // observable so "a references hit opened its file" is a fact about a call.
    openSlidePanel: vi.fn().mockResolvedValue(undefined),
    closeSlidePanelTab: vi.fn(),
    setActiveInPane: vi.fn(),
    moveTabBetweenPanes: vi.fn(),
    setFocusedPane: vi.fn(),
  };
  store.setFileDirty.mockImplementation((path: string, dirty: boolean) => {
    store.dirtyFiles = dirty
      ? store.dirtyFiles.includes(path)
        ? store.dirtyFiles
        : [...store.dirtyFiles, path]
      : store.dirtyFiles.filter((p) => p !== path);
    emit();
  });
  store.setActiveInPane.mockImplementation((paneId: string, path: string) => {
    store.slidePanes = store.slidePanes.map((p) => (p.id === paneId ? { ...p, active: path } : p));
    store.slidePanelActiveTab = path;
    store.focusedPaneId = paneId;
    emit();
  });
  store.setFocusedPane.mockImplementation((paneId: string) => {
    store.focusedPaneId = paneId;
    emit();
  });
  store.setSlidePanelTabContent.mockImplementation((path: string, content: string) => {
    store.slidePanelTabs = store.slidePanelTabs.map((t) => (t.path === path ? { ...t, content } : t));
  });

  // `useStore` is called as a hook, so it has to actually subscribe. Selector
  // results are read straight off the mutable object, which is what the rest of
  // this file already assumes when it reads `storeState.dirtyFiles`.
  const useStore = ((selector?: (s: typeof store) => unknown) => {
    if (!useSyncExternalStore) {
      throw new Error('the test harness was rendered before h.setReact() ran');
    }
    useSyncExternalStore(
      (l: () => void) => {
        storeListeners.add(l);
        return () => { storeListeners.delete(l); };
      },
      () => version,
      () => version,
    );
    return selector ? selector(store) : store;
  }) as unknown as {
    (selector?: (s: typeof store) => unknown): unknown;
    getState: () => typeof store;
    subscribe: (l: (s: unknown, p: unknown) => void) => () => void;
  };
  useStore.getState = () => store;
  useStore.subscribe = (l) => {
    const wrapped = () => l(store, store);
    storeListeners.add(wrapped);
    return () => {
      storeListeners.delete(wrapped);
    };
  };

  // The real library's module-level `viewStates` cache, exposed so a test can
  // clear it and so the ordering assertions can see what it holds.
  const viewStates = new Map<string, unknown>();

  return {
    models,
    editors,
    editorPaths,
    viewStates,
    createModel,
    makeModel,
    makeEditor,
    makeDiffEditor,
    emit,
    /**
     * When true the stand-in calls `onMount` from a microtask instead of during
     * the child's mount effect.
     *
     * This is the DEFAULT FALSE only so the existing synchronous tests keep
     * reading the way they were written. The real library never calls `onMount`
     * during the first commit - it fires from the `.then()` of `loader.init()`,
     * i.e. after every effect of the mounting render has already run. A
     * synchronous stand-in therefore hides a whole class of bug: any surface
     * logic that reads the editor instance from a MOUNT effect silently sees
     * `null` in production and works in tests. The tests below that set this are
     * the ones that pin the production ordering.
     */
    asyncMount: false,
    /** Hand React to the store double. Called once, from the module body, before
     *  the first render - a hoisted factory cannot import it itself. */
    setReact: (mod: { useSyncExternalStore: typeof useSyncExternalStore }) => {
      useSyncExternalStore = mod.useSyncExternalStore;
    },
    create: vi.fn(),
    createDiffEditor: vi.fn(),
    defineTheme: vi.fn(),
    setTheme: vi.fn(),
    // Every diff editor this harness built, and the `path` bindings in order —
    // the diff view's own version of `editorPaths`, so "the diff's models are
    // namespaced off file://" is an assertion rather than a claim.
    diffEditors: [] as unknown[],
    diffModelPaths: [] as string[],
    decorationCollections: [] as { set: ReturnType<typeof vi.fn>; clear: ReturnType<typeof vi.fn> }[],
    // Carries the effect, not just the record - see `fontMetrics` above.
    remeasureFonts: vi.fn(remeasureFontsImpl),
    remeasureFontsImpl,
    fontMetrics,
    configuredLineHeight: CONFIGURED_LINE_HEIGHT,

    // -- Store double --
    store,
    useStore,

    // -- LSP client double --
    lsp: {
      didOpen: vi.fn(),
      didChange: vi.fn(),
      didClose: vi.fn(),
      startServer: vi.fn(),
      isRunning: vi.fn(),
      getDocumentSymbolsTyped: vi.fn(),
      getCompletionsTyped: vi.fn(),
      getHover: vi.fn(),
      getDefinition: vi.fn(),
      getReferences: vi.fn(),
      getSignatureHelpTyped: vi.fn(),
      sendSafeRequest: vi.fn(),
      getCodeActions: vi.fn(),
      applyCodeAction: vi.fn(),
      rename: vi.fn(),
      formatDocument: vi.fn(),
    },

    // -- Debug store double --
    debug: {
      breakpoints: {} as Record<string, { line: number; enabled: boolean }[]>,
      toggleBreakpoint: vi.fn(),
    },
  };
});

vi.mock('monaco-editor', () => {
  class Emitter {
    listeners: ((e: unknown) => void)[] = [];
    event = (cb: (e: unknown) => void) => {
      this.listeners.push(cb);
      return { dispose: () => {} };
    };
    fire(e: unknown) { for (const cb of this.listeners) cb(e); }
    dispose() {}
  }
  return {
    editor: {
      create: h.create,
      createDiffEditor: h.createDiffEditor,
      defineTheme: h.defineTheme,
      setTheme: h.setTheme,
      getModel: (uri: { toString(): string }) => h.models.get(uri.toString()) ?? null,
      // monaco's own model registry: the text is a constructor argument, so a
      // model that has just been created is NOT the result of a setValue.
      createModel: (value: string, languageId: string, uri: { toString(): string }) => h.createModel(value, languageId, uri.toString()),
      getModels: () => [...h.models.values()],
      getEditors: () => [],
      setModelMarkers: vi.fn(),
      remeasureFonts: h.remeasureFonts,
      onDidCreateModel: () => ({ dispose: () => {} }),
      onDidCreateEditor: () => ({ dispose: () => {} }),
      createDecorationsCollection: () => ({ set: vi.fn(), clear: vi.fn(), dispose: vi.fn() }),
      OverviewRulerLane: { Right: 1 },
      MouseTargetType: {
        GUTTER_GLYPH_MARGIN: 2,
        GUTTER_LINE_NUMBERS: 3,
        GUTTER_LINE_DECORATIONS: 4,
        CONTENT_TEXT: 6,
        CONTENT_EMPTY: 7,
      },
      TrackedRangeStickiness: { NeverGrowsWhenTypingAtEdges: 1 },
    },
    Uri: {
      parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\//, '/') }),
    },
    Range: class {
      constructor(
        public startLineNumber = 1,
        public startColumn = 1,
        public endLineNumber = 1,
        public endColumn = 1,
      ) {}
      isEmpty() {
        return this.startLineNumber === this.endLineNumber && this.startColumn === this.endColumn;
      }
      getStartPosition() {
        return { lineNumber: this.startLineNumber, column: this.startColumn };
      }
      getEndPosition() {
        return { lineNumber: this.endLineNumber, column: this.endColumn };
      }
    },
    KeyMod: { CtrlCmd: 2048, Shift: 1024, Alt: 512 },
    KeyCode: {
      KeyS: 49, KeyD: 34, KeyL: 42, KeyI: 39, KeyZ: 56,
      Equal: 86, Minus: 88, Digit0: 21, KeyK: 50,
      F12: 93, Escape: 9,
      NumpadAdd: 109, NumpadSubtract: 111,
    },
    Position: class {
      constructor(public lineNumber = 1, public column = 1) {}
      isIPosition(other: unknown): boolean {
        return !!other && typeof (other as { lineNumber?: unknown }).lineNumber === 'number';
      }
      static lift(other: { lineNumber: number; column: number }): { lineNumber: number; column: number } {
        return other;
      }
    },
    MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
    Emitter,
    languages: {
      getLanguages: () => [{ id: 'typescript' }, { id: 'plaintext' }],
      registerCompletionItemProvider: vi.fn(),
      registerHoverProvider: vi.fn(),
      registerDefinitionProvider: vi.fn(),
      registerReferenceProvider: vi.fn(),
      registerDocumentSymbolProvider: vi.fn(),
      registerDocumentFormattingEditProvider: vi.fn(),
      registerSignatureHelpProvider: vi.fn(),
      registerInlayHintsProvider: vi.fn(),
      registerCodeActionProvider: vi.fn(),
      registerRenameProvider: vi.fn(),
      registerDeclarationProvider: vi.fn(),
      registerTypeDefinitionProvider: vi.fn(),
      registerImplementationProvider: vi.fn(),
      registerDocumentHighlightProvider: vi.fn(),
      registerFoldingRangeProvider: vi.fn(),
      registerDocumentSemanticTokensProvider: vi.fn(),
      CompletionItemKind: { Text: 0, Method: 1, Function: 2, Constructor: 3, Field: 4, Variable: 5 },
      SymbolKind: { Module: 1, Namespace: 2, Class: 4, Method: 5, Variable: 13 },
      InlayHintKind: { Type: 1, Parameter: 2 },
    },
  };
});

vi.mock('@monaco-editor/react', async () => {
  // A faithful stand-in for the real library, because the whole point of the
  // surface is the contract the library provides on a `path` change:
  //
  //   1. a model REGISTRY keyed by `path` — get-or-create, never re-seeded;
  //   2. `setModel()` on the live editor when `path` changes, with
  //      `saveViewState` doing a save of the OUTGOING path and a restore of the
  //      INCOMING one around the call;
  //   3. `defaultValue` seeding a model only at creation, so a swap can never
  //      re-seed a buffer that is already holding unsaved edits.
  //
  // Anything less than this and a test of "one editor, N tabs" would be testing
  // the stand-in rather than the surface.
  const React = await import('react');
  const monaco = await import('monaco-editor');
  type Model = ReturnType<typeof h.makeModel>;
  type Props = {
    path: string;
    defaultValue?: string;
    value?: string;
    language?: string;
    defaultLanguage?: string;
    theme?: string;
    saveViewState?: boolean;
    keepCurrentModel?: boolean;
    options: Record<string, unknown>;
    onMount: (editor: unknown) => void;
    onChange?: (value: string) => void;
  };
  type DiffProps = {
    original: string;
    modified: string;
    originalModelPath?: string;
    modifiedModelPath?: string;
    originalLanguage?: string;
    modifiedLanguage?: string;
    language?: string;
    theme?: string;
    keepCurrentOriginalModel?: boolean;
    keepCurrentModifiedModel?: boolean;
    options: Record<string, unknown>;
    onMount: (editor: unknown) => void;
  };

  // The real library's module-level `viewStates` cache (`h.viewStates`).

  // The real library's `getOrCreateModel` verbatim: an existing model for the
  // URI is returned AS IS, so a swap can never re-seed a buffer, and only a
  // genuinely new URI reaches `createModel`.
  function getOrCreateModel(value: string, languageId: string, path: string): Model {
    const uri = monaco.Uri.parse(path);
    return (monaco.editor.getModel(uri) as unknown as Model | null)
      ?? (monaco.editor.createModel(value, languageId, uri) as unknown as Model);
  }

  return {
    loader: { config: vi.fn() },
    default: function StandInEditor(props: Props) {
      const ref = React.useRef<HTMLDivElement | null>(null);
      const editorRef = React.useRef<ReturnType<typeof h.makeEditor> | null>(null);
      const [isReady, setIsReady] = React.useState(false);
      const optionsRef = React.useRef(props.options);
      optionsRef.current = props.options;
      // The path the editor is currently bound to. The real library uses
      // `usePrevious(path)`, which resolves to exactly this.
      const boundPath = React.useRef(props.path);
      const onChangeRef = React.useRef(props.onChange);
      onChangeRef.current = props.onChange;

      // The ORDER in which this stand-in was bound to a path: the mount, then
      // every swap, with no repeats. A second entry for a path already in the
      // list is therefore a second editor, never a re-render - which is what
      // makes `[A, B, A]` readable as a round trip and `[A, A]` readable as a
      // second mount.
      React.useEffect(() => {
        h.editorPaths.push(props.path);
      }, [props.path]);

      // createEditor - once. `value || defaultValue`, the library's own order.
      React.useEffect(() => {
        const model = getOrCreateModel(
          props.value || props.defaultValue || '',
          props.language || props.defaultLanguage || '',
          props.path,
        );
        const editor = h.makeEditor(model as never);
        editorRef.current = editor;
        monaco.editor.create(ref.current as HTMLElement, {
          model: model as unknown as import('monaco-editor').editor.ITextModel,
          automaticLayout: true,
          ...optionsRef.current,
        });
        if (props.saveViewState) {
          editor.restoreViewState(h.viewStates.get(props.path) as never);
        }
        monaco.editor.setTheme(props.theme ?? 'light');
        h.editors.push(editor);
        if (h.asyncMount) {
          // Faithful to the real library: `onMount` fires from the `.then()` of
          // `loader.init()`, never inside the mounting commit's effects. A
          // cancelled mount must not call back into an unmounted surface.
          let cancelled = false;
          queueMicrotask(() => { if (!cancelled) props.onMount(editor); });
          setIsReady(true);
          return () => {
            cancelled = true;
            // `keepCurrentModel` is the library's own flag for "this model is
            // the registry's, not the editor's" — it keeps the model AND stashes
            // the outgoing view state, which is what lets the diff view unmount
            // the file editor without destroying an unsaved buffer.
            if (!props.keepCurrentModel) {
              (editorRef.current?.getModel() as Model | null)?.dispose();
            } else if (props.saveViewState) {
              h.viewStates.set(props.path, editorRef.current?.saveViewState() ?? null);
            }
            editorRef.current?.dispose();
            editorRef.current = null;
          };
        }
        props.onMount(editor);
        setIsReady(true);
        return () => {
          // disposeEditor: drop the change subscription, dispose the ATTACHED
          // model (models the registry losing the file you were on), then the
          // editor. Note this does NOT touch the other paths' models, which is
          // why a tab switch must not unmount this component.
          // `keepCurrentModel` is the library's own flag for "this model is the
          // registry's, not the editor's": it stashes the outgoing view state
          // and leaves the model alone, which is what lets the diff view
          // unmount the file editor without destroying an unsaved buffer.
          if (!props.keepCurrentModel) {
            (editorRef.current?.getModel() as Model | null)?.dispose();
          } else if (props.saveViewState) {
            h.viewStates.set(props.path, editorRef.current?.saveViewState() ?? null);
          }
          editorRef.current?.dispose();
          editorRef.current = null;
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
      }, []);

      // The swap. Depends on `path` only, exactly like the library's useUpdate.
      // `defaultValue || value` — the library's own order, and the reason the
      // seeding rule holds: `getOrCreateModel` ignores the text entirely for a
      // URI the registry already knows.
      React.useEffect(() => {
        if (!isReady) return;
        const editor = editorRef.current;
        if (!editor) return;
        const model = getOrCreateModel(
          props.defaultValue || props.value || '',
          props.language || props.defaultLanguage || '',
          props.path,
        );
        if (model !== editor.getModel()) {
          if (props.saveViewState) {
            h.viewStates.set(boundPath.current, editor.saveViewState());
          }
          editor.setModel(model as never);
          if (props.saveViewState) {
            editor.restoreViewState(h.viewStates.get(props.path) as never);
          }
        }
        boundPath.current = props.path;
        // eslint-disable-next-line react-hooks/exhaustive-deps
      }, [props.path, isReady]);

      React.useEffect(() => {
        editorRef.current?.updateOptions(optionsRef.current);
      }, [props.options]);

      // The library re-subscribes onDidChangeModelContent whenever `onChange`
      // changes identity - which is why the surface keeps handleChange stable.
      React.useEffect(() => {
        if (!isReady || !props.onChange) return;
        const editor = editorRef.current;
        if (!editor) return;
        // useEffect needs a cleanup FUNCTION; the subscription is a disposable
        // object, so return an arrow rather than the disposable itself.
        const sub = editor.onDidChangeModelContent(() => {
          onChangeRef.current?.(editor.getValue());
        });
        return () => sub.dispose();
      }, [isReady, props.onChange]);

      return React.createElement('div', { ref, 'data-testid': 'monaco-host' });
    },
    /**
     * A faithful stand-in for the library's `DiffEditor`, for the same reasons
     * the single editor's stand-in exists:
     *
     *   1. a model REGISTRY keyed by `originalModelPath` / `modifiedModelPath`,
     *      get-or-create, so the diff's two sides are models like any other;
     *   2. `createDiffEditor(...)` returning a pair of editors, so a liveness
     *      check that reads BOTH models behaves the way it will in production;
     *   3. `keepCurrentOriginalModel` / `keepCurrentModifiedModel` honoured on
     *      unmount, which is the flag that decides whether closing a diff takes
     *      its models with it;
     *   4. the `original` / `modified` props pushed into the models with
     *      `setValue` when they change - so "a refresh re-seeds the diff" is
     *      observable, and a model created empty is observably not.
     */
    DiffEditor: function StandInDiffEditor(props: DiffProps) {
      const ref = React.useRef<HTMLDivElement | null>(null);
      const editorRef = React.useRef<ReturnType<typeof h.makeDiffEditor> | null>(null);
      const [isReady, setIsReady] = React.useState(false);
      const optionsRef = React.useRef(props.options);
      optionsRef.current = props.options;
      const pathsRef = React.useRef({ original: props.originalModelPath, modified: props.modifiedModelPath });
      const textsRef = React.useRef({ original: props.original, modified: props.modified });

      React.useEffect(() => {
        h.diffModelPaths.push(`${props.originalModelPath} -> ${props.modifiedModelPath}`);
      }, [props.originalModelPath, props.modifiedModelPath]);

      // The mount: two models, one diff editor, both registry keys.
      React.useEffect(() => {
        const original = getOrCreateModel(
          props.original || '',
          props.originalLanguage || props.language || '',
          props.originalModelPath || '',
        );
        const modified = getOrCreateModel(
          props.modified || '',
          props.modifiedLanguage || props.language || '',
          props.modifiedModelPath || '',
        );
        const editor = h.makeDiffEditor(original as never, modified as never);
        editorRef.current = editor;
        // The real library creates the diff editor with options only and then
        // calls `setModel({ original, modified })` — `model` is not a
        // construction option on a diff editor.
        monaco.editor.createDiffEditor(ref.current as HTMLElement, {
          automaticLayout: true,
          ...optionsRef.current,
        });
        editor.setModel({ original, modified } as never);
        monaco.editor.setTheme(props.theme ?? 'light');
        h.diffEditors.push(editor);
        if (h.asyncMount) {
          let cancelled = false;
          queueMicrotask(() => { if (!cancelled) props.onMount(editor); });
          setIsReady(true);
          return () => {
            cancelled = true;
            disposeDiffModels(editor, props);
            editor.dispose();
            editorRef.current = null;
          };
        }
        props.onMount(editor);
        setIsReady(true);
        return () => {
          disposeDiffModels(editor, props);
          editor.dispose();
          editorRef.current = null;
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
      }, []);

      /** The library's `I()` helper: each side is disposed unless its
       *  `keepCurrent*Model` flag says the registry owns it. */
      function disposeDiffModels(
        editor: NonNullable<typeof editorRef.current>,
        p: DiffProps,
      ): void {
        if (!p.keepCurrentOriginalModel) {
          (editor.getOriginalEditor().getModel() as Model | null)?.dispose();
        }
        if (!p.keepCurrentModifiedModel) {
          (editor.getModifiedEditor().getModel() as Model | null)?.dispose();
        }
      }

      // The `useUpdate` on the texts and the two model paths: a new URI is a
      // `setModel` on that side, and new text on a side already bound is a
      // `setValue` on its model - which is the library's own behaviour and the
      // reason a refresh re-seeds rather than going stale.
      React.useEffect(() => {
        if (!isReady) return;
        const editor = editorRef.current;
        if (!editor) return;
        const nextPaths = { original: props.originalModelPath, modified: props.modifiedModelPath };
        const nextTexts = { original: props.original, modified: props.modified };
        const originalChanged = nextPaths.original !== pathsRef.current.original;
        const modifiedChanged = nextPaths.modified !== pathsRef.current.modified;
        if (originalChanged || modifiedChanged) {
          const original = originalChanged
            ? getOrCreateModel(props.original || '', props.originalLanguage || props.language || '', nextPaths.original || '')
            : (editor.getOriginalEditor().getModel() as Model);
          const modified = modifiedChanged
            ? getOrCreateModel(props.modified || '', props.modifiedLanguage || props.language || '', nextPaths.modified || '')
            : (editor.getModifiedEditor().getModel() as Model);
          editor.setModel({ original, modified } as never);
          pathsRef.current = nextPaths;
        }
        if (nextTexts.original !== textsRef.current.original) {
          (editor.getOriginalEditor().getModel() as Model | null)?.setValue(nextTexts.original ?? '');
        }
        if (nextTexts.modified !== textsRef.current.modified) {
          (editor.getModifiedEditor().getModel() as Model | null)?.setValue(nextTexts.modified ?? '');
        }
        textsRef.current = nextTexts;
        // eslint-disable-next-line react-hooks/exhaustive-deps
      }, [
        props.original,
        props.modified,
        props.originalModelPath,
        props.modifiedModelPath,
        isReady,
      ]);

      React.useEffect(() => {
        editorRef.current?.updateOptions(optionsRef.current);
      }, [props.options]);

      return React.createElement('div', { ref, 'data-testid': 'monaco-diff-host' });
    },
  };
});

// -- Worker / language-registration mocks (Vite ?worker&url cannot run in jsdom
//    and the Monarch registrations need a real monaco) ---------------------
vi.mock('../../../lib/editor/workers/editor.worker?worker&url', () => ({ default: 'mock-editor-worker' }));
vi.mock('../../../lib/editor/workers/ts.worker?worker&url', () => ({ default: 'mock-ts-worker' }));
vi.mock('../../../lib/editor/workers/json.worker?worker&url', () => ({ default: 'mock-json-worker' }));
vi.mock('../../../lib/editor/workers/css.worker?worker&url', () => ({ default: 'mock-css-worker' }));
vi.mock('../../../lib/editor/workers/html.worker?worker&url', () => ({ default: 'mock-html-worker' }));
vi.mock('../../../lib/editor/languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../../../lib/editor/languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));

// -- Store / API mocks --------------------------------------------------------
// Only `useStore` is doubled. `useEditorTabStore` — the path-keyed slice that
// now holds the dirty affordance, breadcrumbs, blame HUD and view state - is
// the REAL one, because the properties under test (a value-equal patch bails
// out instead of re-rendering, a record is dropped when its tab closes) only
// mean anything against the implementation.
vi.mock('../../../store', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../store')>();
  return { ...actual, useStore: h.useStore };
});

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn().mockResolvedValue(null),
  convertFileSrc: (p: string) => `asset://localhost/${p}`,
}));

vi.mock('../../../store/haruStore', () => ({
  useHaruStore: (selector: (s: unknown) => unknown) =>
    selector({ currentProject: { path: 'C:/p' }, projects: [] }),
}));

vi.mock('../../ui/resizable', () => ({
  ResizablePanelGroup: ({ children }: { children?: unknown }) => <div>{children as never}</div>,
  ResizablePanel: ({ children }: { children?: unknown }) => <div>{children as never}</div>,
  ResizableHandle: () => <div />,
}));

vi.mock('../../UnsavedWorkDialog', () => ({ UnsavedFileConfirm: () => null }));

vi.mock('../../../lib/lsp/lspClient', () => ({ getLspClient: () => h.lsp }));

// The double honours the selector: a zustand selector hook is CALLED with the
// state. The editor status selector (`hooks/useEditorStatus`) reads
// `serverStatuses` through a plain selector, and a double that drops it hands the
// hook the whole store where a Map belongs.
vi.mock('../../../lib/lsp/lspStore', () => {
  const state = { diagnostics: new Map(), getDiagnostics: () => [], serverStatuses: new Map() };
  return {
    useLspStore: Object.assign(
      (selector?: (s: typeof state) => unknown) => (selector ? selector(state) : state),
      { getState: () => state, subscribe: () => () => {} },
    ),
  };
});

vi.mock('../../../lib/api/git', () => ({
  gitBlame: vi.fn().mockResolvedValue([]),
  // The real payload shape, banner and all: `fetch_diff` prints the per-line
  // content of a `DiffFormat::Patch` walk under a `-- unstaged --` header, which
  // is what `gitDiffSource` splits on.
  gitDiff: vi.fn().mockResolvedValue(['No diff - file may be untracked. Use \'git add\' to stage.']),
}));
vi.mock('../../../lib/api/files', () => ({
  sandboxRoot: () => 'C:/p',
  readFile: vi.fn().mockResolvedValue(''),
}));

vi.mock('../../../store/debugStore', () => ({
  useDebugStore: Object.assign(
    () => ({ breakpoints: h.debug.breakpoints }),
    { getState: () => h.debug, subscribe: () => () => {} },
  ),
}));

class RO {
  observe() {}
  unobserve() {}
  disconnect() {}
}
(globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;

/**
 * A ResizeObserver the test drives by hand. jsdom never lays anything out, so
 * a `display: none` -> `display: flex` reveal - the one event the whole
 * collapsed-view report hangs on - is unobservable without this. It is
 * installed only by the tests that need it; everything else keeps the no-op
 * `RO` above.
 */
class ControllableRO {
  /** The instance the surface under test constructed. */
  static last: ControllableRO | null = null;
  readonly callback: (entries: unknown[]) => void;
  readonly observed: Element[] = [];
  constructor(callback: (entries: unknown[]) => void) {
    this.callback = callback;
    ControllableRO.last = this;
  }
  observe(el: Element) { this.observed.push(el); }
  unobserve() {}
  disconnect() {}
  /** Deliver one observation with the given content-box size. */
  fire(width: number, height: number): void {
    this.callback([{ target: this.observed[0], contentRect: { width, height, top: 0, left: 0 } }]);
  }
}

function installControllableRO(): void {
  ControllableRO.last = null;
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = ControllableRO;
}

function removeControllableRO(): void {
  (globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;
}

/**
 * jsdom implements no FontFaceSet, so stand one up. `ready` stays pending until
 * the test settles it - which is precisely the window in which monaco would be
 * measuring the fallback's metrics if nothing re-measured afterwards.
 */
class FakeFontFaceSet {
  private settleReady!: (v: FakeFontFaceSet) => void;
  readonly ready: Promise<FakeFontFaceSet> = new Promise((res) => {
    this.settleReady = res;
  });
  settle(): void {
    this.settleReady(this);
  }
}

function installFontFaceSet(): FakeFontFaceSet {
  const set = new FakeFontFaceSet();
  Object.defineProperty(document, 'fonts', { value: set, configurable: true, writable: true });
  return set;
}

function removeFontFaceSet(): void {
  Object.defineProperty(document, 'fonts', { value: undefined, configurable: true, writable: true });
}

/// <reference types="vite/client" />
import indexCss from '../../../index.css?raw';
import mainHtml from '../../../../index.html?raw';
import agentHtml from '../../../../agent.html?raw';
import * as React from 'react';
import MonacoEditor from '../MonacoEditor';
import SlidePanelViewer, { _resetLastKnownTabContent } from '../../SlidePanelViewer';
import { useEditorTabStore } from '../../../store';

// The hoisted harness cannot import react itself (it runs above every import),
// so the store double is handed the hook here - before the first render.
h.setReact(React);

type MockEditor = ReturnType<typeof h.makeEditor>;
type MockModel = ReturnType<typeof h.makeModel>;
const storeState = h.store;
const lspClient = h.lsp;

const PATH = 'C:/p/src/thing.ts';
const URI = 'file:///C:/p/src/thing.ts';
const PATH_B = 'C:/p/src/other.ts';
const URI_B = 'file:///C:/p/src/other.ts';
const KEY_S = 2048 | 49;
const KEY_EQUAL = 2048 | 86;
const KEY_MINUS = 2048 | 88;
const KEY_0 = 2048 | 21;
const KEY_ALT_Z = 512 | 56;
const KEY_F12 = 93;
const KEY_CTRL_SHIFT_F12 = 2048 | 1024 | 93;
const KEY_CTRL_SHIFT_K = 2048 | 1024 | 50;
const KEY_CTRL_L = 2048 | 42;
const KEY_ALT_L = 512 | 42;
const KEY_CTRL_SHIFT_D = 2048 | 1024 | 34;
const KEY_ESCAPE = 9;

function renderEditor() {
  return render(<MonacoEditor path={PATH} name="thing.ts" content="export const a = 1;" />);
}

/** Re-render the SAME mounted surface on a different file - the model swap.
 *  `render()` a second time would mount a SECOND surface (and leave the first
 *  one alive), which is the bug this file exists to catch, not a swap. */
function renderEditorFor(view: { rerender: (ui: React.ReactElement) => void }, path: string, name: string, content: string) {
  view.rerender(<MonacoEditor path={path} name={name} content={content} />);
}

function createdOptions(): Record<string, unknown> {
  expect(h.create).toHaveBeenCalledTimes(1);
  return h.create.mock.calls[0][1] as Record<string, unknown>;
}

function mountedEditor(): MockEditor {
  const editor = h.editors[h.editors.length - 1];
  if (!editor) throw new Error('no editor was created');
  return editor as MockEditor;
}

function modelFor(uri: string): MockModel {
  const m = h.models.get(uri);
  if (!m) throw new Error(`no model for ${uri}`);
  return m as MockModel;
}

/** Last argument of the most recent `updateOptions` call. */
function lastOptions(editor: MockEditor): Record<string, unknown> {
  const calls = editor.updateOptions.mock.calls;
  return calls[calls.length - 1][0] as Record<string, unknown>;
}

/** Last arguments of the most recent `addNotification` call. */
function lastNotification(): [string, string] {
  const calls = storeState.addNotification.mock.calls;
  return calls[calls.length - 1] as [string, string];
}

/** The last call's first argument - the shape every "what did this collection
 *  last receive" assertion needs. Written out rather than `Array.prototype.at`,
 *  which is past this tsconfig's lib. */
function lastArg<T>(calls: unknown[][]): T | undefined {
  return calls.length === 0 ? undefined : (calls[calls.length - 1][0] as T);
}

function typeInEditor() {
  const editor = mountedEditor();
  for (const cb of editor.changeListeners) cb();
}

/** A REAL edit: moves the buffer and then fires the same events monaco would.
 *  `typeInEditor` only fires the events, which is enough for a dirty-edge test
 *  but leaves the model's text alone - a view-state or content-preservation
 *  assertion needs the text to actually move. */
function typeTextInEditor(text: string) {
  const editor = mountedEditor();
  const model = editor.getModel() as MockModel;
  model.setValue(text);
  for (const cb of editor.changeListeners) cb();
}

/** Move the caret, the way a click in the text does. */
function moveCursor(lineNumber: number, column = 1) {
  mountedEditor().setPosition({ lineNumber, column });
}

/** Scroll the surface, the way a wheel over it does. */
function scrollEditorTo(scrollTop: number) {
  mountedEditor().__scroll(scrollTop);
}

function focusEditorText() {
  const editor = mountedEditor();
  for (const cb of editor.focusListeners) cb();
}

/** 40 lines - the reported file is 537, and 20 is the deepest line the
    collapsed-view invariant reads. */
const TALL_FILE = Array.from({ length: 40 }, (_, i) => `const line${i + 1} = ${i + 1};`).join('\n');

/** The panel-managed box monaco's `automaticLayout` reads, i.e. the div that
    wraps the stand-in editor. jsdom pins it at 0, so the test sets it. */
function editorHost(): HTMLElement {
  const host = screen.getByTestId('monaco-host').parentElement;
  if (!host) throw new Error('the editor host is not mounted');
  return host as HTMLElement;
}

function setHostSize(width: number, height: number): void {
  const host = editorHost();
  Object.defineProperty(host, 'clientWidth', { value: width, configurable: true });
  Object.defineProperty(host, 'clientHeight', { value: height, configurable: true });
}

/** Flush the microtask the ResizeObserver callback defers through, then the two
    animation frames the reveal recovery waits out. */
async function flushReveal(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 80));
}

// -- Real stylesheet / entry-point text, for the font-metrics regression -----
// Read through vite's own `?raw` transform: no node built-ins, so this compiles
// under the app tsconfig (which ships no @types/node). The woff2 files come from
// a glob of public/fonts, so a renamed face fails here instead of silently
// falling back to ui-monospace at runtime.
const shippedFontUrls = import.meta.glob('../../../../public/fonts/*.woff2', {
  query: '?url',
  import: 'default',
  eager: true,
}) as Record<string, string>;
const shippedFontNames = new Set(
  Object.keys(shippedFontUrls).map((p) => '/fonts/' + p.slice(p.lastIndexOf('/') + 1)),
);

function unquote(value: string): string {
  return value.trim().replace(/^['"]|['"]$/g, '');
}

interface FontFace {
  family: string;
  style: string;
  display: string;
  weight: string;
  src: string;
}

function declaredFontFaces(css: string): FontFace[] {
  return [...css.matchAll(/@font-face\s*\{([^}]*)\}/g)].map(([, body]) => ({
    family: unquote(/\bfont-family:\s*([^;]+);/i.exec(body)?.[1] ?? ''),
    style: /\bfont-style:\s*([^;]+);/i.exec(body)?.[1]?.trim() ?? '',
    display: /\bfont-display:\s*([^;]+);/i.exec(body)?.[1]?.trim() ?? '',
    weight: /\bfont-weight:\s*([^;]+);/i.exec(body)?.[1]?.trim() ?? '',
    src: /\bsrc:\s*([^;]+);/i.exec(body)?.[1]?.trim() ?? '',
  }));
}

/** The face monaco would resolve first for the editor's `fontFamily` option. */
function editorPrimaryFamily(): string {
  const stack = String(createdOptions().fontFamily ?? '');
  return unquote(stack.split(',')[0] ?? '');
}

beforeEach(() => {
  h.create.mockClear();
  h.createDiffEditor.mockClear();
  h.defineTheme.mockClear();
  h.setTheme.mockClear();
  h.remeasureFonts.mockClear();
  // Re-install the effect rather than trusting `mockReset` to restore it: the
  // failing-re-measure test below deliberately throws from this mock.
  h.remeasureFonts.mockImplementation(h.remeasureFontsImpl);
  h.fontMetrics.lineHeight = 0;
  h.fontMetrics.reads = 0;
  h.models.clear();
  h.editors.length = 0;
  h.diffEditors.length = 0;
  h.diffModelPaths.length = 0;
  h.decorationCollections.length = 0;
  h.editorPaths.length = 0;
  h.asyncMount = false;
  h.viewStates.clear();
  _resetLastKnownTabContent();
  // The real path-keyed slice, reset so a record (a parked conflict, a dirty
  // flag) cannot leak from one test into the next.
  useEditorTabStore.setState({ editorTabs: {} });
  localStorage.clear();
  storeState.dirtyFiles = [];
  storeState.slidePanelActiveTab = null;
  storeState.slidePanelTabs = [];
  storeState.slidePanes = [];
  storeState.focusedPaneId = 'main';
  storeState.setFileDirty.mockClear();
  storeState.addNotification.mockClear();
  storeState.closeSlidePanelTab.mockClear();
  storeState.setActiveInPane.mockClear();
  storeState.moveTabBetweenPanes.mockClear();
  storeState.setFocusedPane.mockClear();
  storeState.setSlidePanelTabContent.mockClear();
  storeState.openSlidePanel.mockClear().mockResolvedValue(undefined);
  for (const fn of Object.values(lspClient)) fn.mockReset();
  lspClient.didOpen.mockResolvedValue(undefined);
  lspClient.didChange.mockResolvedValue(undefined);
  lspClient.didClose.mockResolvedValue(undefined);
  lspClient.startServer.mockResolvedValue('srv');
  lspClient.isRunning.mockReturnValue(true);
  lspClient.getDocumentSymbolsTyped.mockResolvedValue([]);
  lspClient.getCompletionsTyped.mockResolvedValue([]);
  lspClient.getHover.mockResolvedValue(null);
  lspClient.getDefinition.mockResolvedValue(null);
  lspClient.getReferences.mockResolvedValue(null);
  lspClient.getSignatureHelpTyped.mockResolvedValue(null);
  lspClient.sendSafeRequest.mockResolvedValue(null);
  lspClient.getCodeActions.mockResolvedValue([]);
  lspClient.applyCodeAction.mockResolvedValue(null);
  lspClient.rename.mockResolvedValue(null);
  lspClient.formatDocument.mockResolvedValue([]);
  (invoke as unknown as ReturnType<typeof vi.fn>).mockReset().mockResolvedValue(undefined);
  (gitDiff as unknown as ReturnType<typeof vi.fn>)
    .mockReset()
    .mockResolvedValue(['No diff - file may be untracked. Use \'git add\' to stage.']);
  (readFile as unknown as ReturnType<typeof vi.fn>).mockReset().mockResolvedValue('');
  // The agent-decorations registry is the real singleton (it is not mocked),
  // and it is process-scoped: a test that leaves an editor registered would
  // hand the next one a stale instance.
  _resetAgentDecorationsForTesting();
  useEditorSettings.setState({ ...EDITOR_SETTINGS_DEFAULTS });
});

afterEach(() => {
  cleanup();
  removeFontFaceSet();
  removeControllableRO();
});

/* --------------------------------------------------------------------------- */

describe('editor options reach monaco.editor.create', () => {
  it('passes the persisted settings, not hardcoded values', () => {
    renderEditor();
    const opts = createdOptions();

    expect(opts.fontSize).toBe(EDITOR_SETTINGS_DEFAULTS.fontSize);
    expect(opts.lineHeight).toBe(EDITOR_SETTINGS_DEFAULTS.lineHeight);
    expect(opts.tabSize).toBe(EDITOR_SETTINGS_DEFAULTS.tabSize);
    expect(opts.wordWrap).toBe(EDITOR_SETTINGS_DEFAULTS.wordWrap);
    expect(opts.renderWhitespace).toBe(EDITOR_SETTINGS_DEFAULTS.renderWhitespace);
    expect(opts.stickyScroll).toEqual({ enabled: EDITOR_SETTINGS_DEFAULTS.stickyScroll });
    expect(opts.inlayHints).toEqual({ enabled: 'on' });
    expect(opts.fontFamily).toContain('JetBrains Mono');
    expect((opts.minimap as { enabled: boolean }).enabled).toBe(EDITOR_SETTINGS_DEFAULTS.minimap);
    expect(opts.multiCursorModifier).toBe('alt');
    expect(opts.columnSelection).toBe(true);
    expect(opts.contextmenu).toBe(false);
    expect(opts.automaticLayout).toBe(true);
  });

  it('scaling the stored font size rescales what monaco receives', () => {
    act(() => {
      useEditorSettings.getState().setFontSize(20);
      useEditorSettings.getState().setLineHeight(30);
    });
    renderEditor();
    const opts = createdOptions();
    expect(opts.fontSize).toBe(20);
    expect(opts.lineHeight).toBe(30);
  });

  it('a settings change is pushed to the live editor via updateOptions', () => {
    renderEditor();
    const editor = mountedEditor();
    editor.updateOptions.mockClear();

    act(() => {
      useEditorSettings.getState().setWordWrap('on');
      useEditorSettings.getState().toggleMinimap();
    });

    expect(editor.updateOptions).toHaveBeenCalled();
    const last = lastOptions(editor);
    expect(last.wordWrap).toBe('on');
    expect((last.minimap as { enabled: boolean }).enabled).toBe(false);
  });
});

describe('editor zoom keys', () => {
  it('Alt+Z toggles word wrap through the persisted setting', () => {
    renderEditor();
    const editor = mountedEditor();
    expect(useEditorSettings.getState().wordWrap).toBe('bounded');
    act(() => editor.commands.get(KEY_ALT_Z)?.());
    expect(useEditorSettings.getState().wordWrap).toBe('off');
    act(() => editor.commands.get(KEY_ALT_Z)?.());
    expect(useEditorSettings.getState().wordWrap).toBe('bounded');
  });

  it('Ctrl+= / Ctrl+- / Ctrl 0 move the persisted zoom and reach the editor', () => {
    renderEditor();
    const editor = mountedEditor();

    act(() => editor.commands.get(KEY_EQUAL)?.());
    expect(useEditorSettings.getState().editorZoom).toBeCloseTo(1.1, 5);

    act(() => editor.commands.get(KEY_MINUS)?.());
    act(() => editor.commands.get(KEY_MINUS)?.());
    expect(useEditorSettings.getState().editorZoom).toBeCloseTo(0.9, 5);

    editor.updateOptions.mockClear();
    act(() => editor.commands.get(KEY_0)?.());
    expect(useEditorSettings.getState().editorZoom).toBe(1);
    const last = lastOptions(editor);
    expect(last.fontSize).toBe(EDITOR_SETTINGS_DEFAULTS.fontSize);
  });
});

describe('whole-line selection', () => {
  // 'const a = 1;' (12) / 'const b = 2;' (12) / 'const c = 3;' (12): max column 13.
  const THREE_LINES = ['const a = 1;', 'const b = 2;', 'const c = 3;'].join('\n');

  function renderThreeLines() {
    return render(<MonacoEditor path={PATH} name="thing.ts" content={THREE_LINES} />);
  }

  /** The selection collection is created last in handleMount, after the
   *  blame/breakpoint/changed/diagnostics/bookmark/inline-blame lanes. */
  function lastSelectedLineDecorations(): unknown[] | undefined {
    const collection = h.decorationCollections[h.decorationCollections.length - 1];
    if (!collection) return undefined;
    const calls = collection.set.mock.calls;
    return calls.length === 0 ? undefined : (calls[calls.length - 1][0] as unknown[]);
  }

  function lastSetSelectionRange(): Record<string, number> | undefined {
    const calls = mountedEditor().setSelection.mock.calls;
    if (calls.length === 0) return undefined;
    return calls[calls.length - 1][0] as Record<string, number>;
  }

  function fireMouseDown(
    targetType: number,
    lineNumber: number,
    opts: { detail?: number; altKey?: boolean; shiftKey?: boolean } = {},
  ) {
    const editor = mountedEditor();
    act(() => {
      for (const cb of editor.mouseDownListeners) {
        cb({
          target: { type: targetType, position: { lineNumber, column: 1 } },
          event: {
            detail: opts.detail ?? 1,
            altKey: opts.altKey ?? false,
            shiftKey: opts.shiftKey ?? false,
            metaKey: false,
          },
        });
      }
    });
  }

  const range = (startLineNumber: number, startColumn: number, endLineNumber: number, endColumn: number) => ({
    startLineNumber,
    startColumn,
    endLineNumber,
    endColumn,
  });

  it('Ctrl+L expands the caret line to the whole line including its newline, and paints the row', () => {
    renderThreeLines();
    const editor = mountedEditor();
    act(() => moveCursor(2, 5));

    act(() => editor.commands.get(KEY_CTRL_L)?.());

    // Character selection: line 2, column 1 → line 3, column 1 (newline in).
    expect(lastSetSelectionRange()).toMatchObject(range(2, 1, 3, 1));
    // Paint: one isWholeLine decoration over model line 2 only.
    expect(lastSelectedLineDecorations()).toEqual([
      expect.objectContaining({
        range: expect.objectContaining(range(2, 1, 2, 1)),
        options: expect.objectContaining({ isWholeLine: true, className: 'haru-selected-line' }),
      }),
    ]);

    // A second Ctrl+L grows by one more line; line 3 is the last line, so the
    // expanded selection ends at its max column instead of a line 4.
    act(() => editor.commands.get(KEY_CTRL_L)?.());
    expect(lastSetSelectionRange()).toMatchObject(range(2, 1, 3, 13));
    expect(lastSelectedLineDecorations()).toEqual([
      expect.objectContaining({
        range: expect.objectContaining(range(2, 1, 3, 1)),
        options: expect.objectContaining({ isWholeLine: true, className: 'haru-selected-line' }),
      }),
    ]);
  });

  it('Alt+L collapses any wider selection to the caret line only', () => {
    renderThreeLines();
    const editor = mountedEditor();
    act(() => editor.setSelection(range(1, 1, 3, 1)));
    act(() => moveCursor(2, 3));

    act(() => editor.commands.get(KEY_ALT_L)?.());

    expect(lastSetSelectionRange()).toMatchObject(range(2, 1, 3, 1));
  });

  it('a line-number gutter press selects the whole line; the glyph margin still toggles breakpoints', () => {
    renderThreeLines();
    h.debug.toggleBreakpoint.mockClear();

    fireMouseDown(3 /* GUTTER_LINE_NUMBERS */, 3);
    // Last line: to its max column (no newline exists to include).
    expect(lastSetSelectionRange()).toMatchObject(range(3, 1, 3, 13));
    expect(lastSelectedLineDecorations()).toEqual([
      expect.objectContaining({
        range: expect.objectContaining(range(3, 1, 3, 1)),
        options: expect.objectContaining({ isWholeLine: true }),
      }),
    ]);

    fireMouseDown(2 /* GUTTER_GLYPH_MARGIN */, 2);
    expect(h.debug.toggleBreakpoint).toHaveBeenCalledWith(PATH, 1);
  });

  it('a triple-click selects the whole line; single/double clicks and shift-triple do not take over', () => {
    renderThreeLines();
    const editor = mountedEditor();

    fireMouseDown(6 /* CONTENT_TEXT */, 1, { detail: 1 });
    expect(editor.setSelection).not.toHaveBeenCalled();
    fireMouseDown(6, 1, { detail: 2 });
    expect(editor.setSelection).not.toHaveBeenCalled();

    fireMouseDown(6, 1, { detail: 3 });
    expect(lastSetSelectionRange()).toMatchObject(range(1, 1, 2, 1));

    // Shift is core's extend-by-lines gesture; the guarantee layer stands
    // aside so it cannot reset an extended selection to one line.
    editor.setSelection.mockClear();
    fireMouseDown(6, 2, { detail: 3, shiftKey: true });
    expect(editor.setSelection).not.toHaveBeenCalled();
  });

  it('a partial selection is not promoted to a whole-line paint', () => {
    renderThreeLines();
    const editor = mountedEditor();

    act(() => editor.setSelection(range(2, 3, 2, 8)));
    expect(lastSelectedLineDecorations()).toEqual([]);

    // Ending at (3,1) covers lines 1–2 completely; line 3 is untouched.
    act(() => editor.setSelection(range(1, 1, 3, 1)));
    expect(lastSelectedLineDecorations()).toEqual([
      expect.objectContaining({ range: expect.objectContaining(range(1, 1, 2, 1)) }),
    ]);

    // A bare caret paints nothing and clears the previous row.
    act(() => editor.setSelection(range(2, 1, 2, 1)));
    expect(lastSelectedLineDecorations()).toEqual([]);
  });

  it('does not re-set the paint when the covered lines do not change', () => {
    renderThreeLines();
    const editor = mountedEditor();
    const collection = h.decorationCollections[h.decorationCollections.length - 1];
    if (!collection) throw new Error('no selection collection');

    act(() => editor.setSelection(range(2, 1, 3, 1)));
    const afterFirst = collection.set.mock.calls.length;
    act(() => editor.setSelection(range(2, 1, 3, 1)));
    expect(collection.set.mock.calls.length).toBe(afterFirst);

    act(() => editor.setSelection(range(2, 3, 2, 8)));
    expect(collection.set.mock.calls.length).toBe(afterFirst + 1);
    act(() => editor.setSelection(range(2, 4, 2, 9)));
    expect(collection.set.mock.calls.length).toBe(afterFirst + 1);
  });

  it('a very long line paints from model bounds, not viewport bounds', () => {
    const longLine = 'x'.repeat(5_000);
    render(<MonacoEditor path={PATH} name="thing.ts" content={`before\n${longLine}\nafter`} />);
    const editor = mountedEditor();

    // One column short of the end: partial, no paint.
    act(() => editor.setSelection(range(2, 1, 2, 5_000)));
    expect(lastSelectedLineDecorations()).toEqual([]);

    // Through the newline: the single model line paints (Monaco emits the
    // width:100% piece per view segment, wrapped or scrolled alike).
    act(() => editor.setSelection(range(2, 1, 3, 1)));
    expect(lastSelectedLineDecorations()).toEqual([
      expect.objectContaining({
        range: expect.objectContaining(range(2, 1, 2, 1)),
        options: expect.objectContaining({ isWholeLine: true, className: 'haru-selected-line' }),
      }),
    ]);
  });
});

describe('dirty tracking and the failed-save guard', () => {
  it('marks the file dirty on the first content change', () => {
    renderEditor();
    storeState.setFileDirty.mockClear();
    act(() => typeInEditor());

    expect(storeState.setFileDirty).toHaveBeenCalledWith(PATH, true);
    expect(storeState.dirtyFiles).toContain(PATH);
  });

  it('clears the dirty marker only after the write succeeds', async () => {
    renderEditor();
    act(() => typeInEditor());
    storeState.setFileDirty.mockClear();
    storeState.addNotification.mockClear();

    await act(async () => {
      await mountedEditor().commands.get(KEY_S)?.();
    });

    expect(invoke).toHaveBeenCalledWith('fs_write_file', expect.objectContaining({ path: PATH }));
    expect(storeState.setFileDirty).toHaveBeenCalledWith(PATH, false);
    expect(storeState.addNotification).toHaveBeenCalledWith('Saved', 'success');
  });

  it('a failed write reports the failure and leaves the dirty marker lit', async () => {
    renderEditor();
    act(() => typeInEditor());
    storeState.setFileDirty.mockClear();
    storeState.addNotification.mockClear();
    (invoke as unknown as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error('disk full'));

    await act(async () => {
      await mountedEditor().commands.get(KEY_S)?.();
    });

    expect(storeState.setFileDirty).not.toHaveBeenCalledWith(PATH, false);
    // The dirty edge is now IDEMPOTENT and reads its own record
    // (`useEditorTabStore.editorTabs[path].dirty`) rather than a per-file ref,
    // so a failed save does not re-send `setFileDirty(path, true)` for a file
    // that is already marked. What has to hold - and is asserted below - is
    // that the marker is still lit in BOTH places it is read from.
    expect(storeState.dirtyFiles).toContain(PATH);
    expect(useEditorTabStore.getState().editorTabs[PATH]?.dirty).toBe(true);
    const failure = lastNotification();
    expect(String(failure?.[0])).toContain('Save failed');
    expect(failure?.[1]).toBe('error');
  });

  it('format on save asks the language server before writing', async () => {
    renderEditor();
    lspClient.formatDocument.mockResolvedValueOnce([
      { range: { start: { line: 0, character: 0 }, end: { line: 0, character: 21 } }, newText: 'export const a = 2;' },
    ]);

    await act(async () => {
      await mountedEditor().commands.get(KEY_S)?.();
    });

    expect(lspClient.formatDocument).toHaveBeenCalledWith('ts', URI);
    expect(invoke).toHaveBeenCalledWith(
      'fs_write_file',
      expect.objectContaining({ content: 'export const a = 2;' }),
    );
  });

  it('format on save is skipped when the setting is off', async () => {
    act(() => useEditorSettings.getState().setFormatOnSave(false));
    renderEditor();

    await act(async () => {
      await mountedEditor().commands.get(KEY_S)?.();
    });

    expect(lspClient.formatDocument).not.toHaveBeenCalled();
  });
});

describe('agent write landing on a dirty buffer', () => {
  const AGENT_TEXT = 'export const a = 99;';

  async function landAgentWrite() {
    (invoke as unknown as ReturnType<typeof vi.fn>).mockImplementation(
      async (cmd: string) => (cmd === 'read_file' ? AGENT_TEXT : undefined),
    );
    act(() => typeInEditor());
    await act(async () => {
      globalEventBus.emit('agent-stream:file_changed', { path: PATH, action: 'agent_write' });
      await new Promise((resolve) => setTimeout(resolve, 30));
    });
  }

  it('raises a conflict prompt and leaves the unsaved buffer untouched', async () => {
    renderEditor();
    await landAgentWrite();

    expect(await screen.findByRole('alertdialog')).toBeInTheDocument();
    // The user's text is still in the model - nothing clobbered it silently.
    expect(mountedEditor().getValue()).toBe('export const a = 1;');
    expect(storeState.dirtyFiles).toContain(PATH);
  });

  it('"Keep mine" discards the incoming write and closes the prompt', async () => {
    renderEditor();
    await landAgentWrite();
    const prompt = await screen.findByRole('alertdialog');

    await act(async () => {
      fireEvent.click(within(prompt).getByText('Keep mine'));
      await Promise.resolve();
    });

    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(mountedEditor().getValue()).toBe('export const a = 1;');
  });

  it('"Use Haru\'s version" replaces the buffer and clears the dirty marker', async () => {
    renderEditor();
    await landAgentWrite();
    const prompt = await screen.findByRole('alertdialog');

    await act(async () => {
      fireEvent.click(within(prompt).getByText("Use Haru's version"));
      await Promise.resolve();
    });

    expect(mountedEditor().getValue()).toBe(AGENT_TEXT);
    expect(storeState.setFileDirty).toHaveBeenCalledWith(PATH, false);
  });
});

describe('context menu wiring', () => {
  it('monaco options leave the context menu to HARU', () => {
    renderEditor();
    expect(createdOptions().contextmenu).toBe(false);
  });

  it('a right-click preventDefaults and opens the HARU menu', async () => {
    renderEditor();
    const editor = mountedEditor();
    const preventDefault = vi.fn();
    act(() => {
      for (const cb of editor.contextMenuListeners) {
        cb({
          event: {
            preventDefault,
            browserEvent: { clientX: 120, clientY: 240 },
            posx: 120,
            posy: 240,
          },
        });
      }
    });
    expect(preventDefault).toHaveBeenCalled();
    const labels = Array.from(document.querySelectorAll('.haru-editor-menu__item-label')).map(
      (n) => n.textContent,
    );
    for (const expected of [
      'Cut', 'Copy', 'Paste',
      'Go to Definition', 'Go to References',
      // The cross-file answer, as a list. A separate entry from "Go to
      // References" on purpose: that one navigates, this one reports.
      'Find all References', 'Peek References',
      'Rename Symbol',
      'Compare with Last Commit',
      'Format Document', 'Format Selection', 'Quick Fix…',
      'Toggle Line Comment', 'Toggle Block Comment',
      'Duplicate Line', 'Move Line Up', 'Move Line Down', 'Delete Line',
      'Add File to Chat', 'Run in Terminal',
    ]) {
      expect(labels, `missing menu item: ${expected}`).toContain(expected);
    }
    // Let the capability probe settle so its state update lands inside act().
    await act(async () => {
      await Promise.resolve();
    });
  });

  it('is keyboard navigable: arrows move the focus ring, Escape dismisses', async () => {
    renderEditor();
    const editor = mountedEditor();
    act(() => {
      for (const cb of editor.contextMenuListeners) {
        cb({
          event: {
            preventDefault: vi.fn(),
            browserEvent: { clientX: 40, clientY: 40 },
            posx: 40,
            posy: 40,
          },
        });
      }
    });
    const menu = document.querySelector('.haru-editor-menu') as HTMLElement;
    expect(menu).not.toBeNull();

    // The first enabled entry takes focus on open.
    await act(async () => {
      await Promise.resolve();
    });
    expect(document.activeElement?.textContent).toContain('Cut');

    act(() => {
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
    });
    expect(document.activeElement?.textContent).toContain('Copy');

    act(() => {
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
    });
    expect(document.activeElement?.textContent).toContain('Paste');

    // The LSP entries (definition, references, rename, format selection, quick
    // fix) have no provider in this harness, so arrows must skip them - landing
    // on "Find all References", which is always enabled because it does not
    // depend on a provider having answered yet.
    act(() => {
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
    });
    expect(document.activeElement?.textContent).toContain('Find all References');

    act(() => {
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
    });
    expect(document.activeElement?.textContent).toContain('Peek References');

    act(() => {
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
    });
    expect(document.activeElement?.textContent).toContain('Compare with Last Commit');

    act(() => {
      fireEvent.keyDown(menu, { key: 'ArrowDown' });
    });
    expect(document.activeElement?.textContent).toContain('Format Document');

    act(() => {
      fireEvent.keyDown(menu, { key: 'End' });
    });
    expect(document.activeElement?.textContent).toContain('Run in Terminal');

    act(() => {
      fireEvent.keyDown(menu, { key: 'Home' });
    });
    expect(document.activeElement?.textContent).toContain('Cut');

    act(() => {
      fireEvent.keyDown(menu, { key: 'Escape' });
    });
    expect(document.querySelector('.haru-editor-menu')).toBeNull();
  });

  it('closes on an outside pointer-down', async () => {
    renderEditor();
    const editor = mountedEditor();
    act(() => {
      for (const cb of editor.contextMenuListeners) {
        cb({
          event: {
            preventDefault: vi.fn(),
            browserEvent: { clientX: 40, clientY: 40 },
            posx: 40,
            posy: 40,
          },
        });
      }
    });
    await act(async () => {
      await Promise.resolve();
    });
    expect(document.querySelector('.haru-editor-menu')).not.toBeNull();

    act(() => {
      fireEvent.mouseDown(document.body);
    });
    expect(document.querySelector('.haru-editor-menu')).toBeNull();
  });
});

/* --------------------------------------------------------------------------- */

/**
 * The collapsed-view regression.
 *
 * monaco measures glyph advances and line height exactly once, when the editor
 * is created, and that single `fontInfo` supplies every line's vertical offset
 * and every glyph's horizontal advance. If the webfont has not applied by then
 * it measures the fallback (`ui-monospace`), and the result is every view line
 * stacked onto line 1 with the gutter digits degrading to dots - silently, and
 * with no error anywhere. It only corrected itself on focus, because that is one
 * of the two events monaco re-measures on.
 *
 * So a font-metrics failure must not be able to pass unnoticed: the surface has
 * to re-measure when the fonts settle and when it takes focus, and the family it
 * measures has to be one the app actually ships.
 */
describe('font metrics cannot go stale silently', () => {
  it('re-measures monaco and re-lays-out once the webfont has settled', async () => {
    const fonts = installFontFaceSet();
    renderEditor();
    const editor = mountedEditor();
    editor.layout.mockClear();
    h.remeasureFonts.mockClear();

    // Nothing may re-measure speculatively before the face has loaded.
    expect(h.remeasureFonts).not.toHaveBeenCalled();

    await act(async () => {
      fonts.settle();
      await fonts.ready;
    });

    expect(h.remeasureFonts).toHaveBeenCalled();
    // ...and the layout monaco derived from the stale metrics is recomputed.
    expect(editor.layout).toHaveBeenCalled();
  });

  it('re-measures when the editor takes text focus', () => {
    installFontFaceSet();
    renderEditor();
    h.remeasureFonts.mockClear();
    act(() => focusEditorText());
    expect(h.remeasureFonts).toHaveBeenCalled();
    expect(mountedEditor().layout).toHaveBeenCalled();
  });

  it('a failing re-measure cannot break the mount', async () => {
    const fonts = installFontFaceSet();
    h.remeasureFonts.mockImplementation(() => {
      throw new Error('font service unavailable');
    });
    expect(() => renderEditor()).not.toThrow();
    await act(async () => {
      fonts.settle();
      await fonts.ready;
    });
    // The surface is still up and still interactive after the throw.
    act(() => focusEditorText());
    expect(mountedEditor().getValue()).toBe('export const a = 1;');
    h.remeasureFonts.mockReset();
  });

  it("the editor's first-choice family is declared by a local @font-face", () => {
    renderEditor();
    const faces = declaredFontFaces(indexCss);
    expect(faces.length).toBeGreaterThan(0);
    expect(faces.map((f) => f.family)).toContain(editorPrimaryFamily());
  });

  it('every @font-face is same-origin, block-displayed, and actually shipped', () => {
    const faces = declaredFontFaces(indexCss);
    for (const face of faces) {
      // `swap` paints the fallback first, which is the measurement bug itself.
      expect(face.display, `${face.family} must not paint a fallback first`).toBe('block');
      // A remote src is both an offline failure and a race with the measurement.
      expect(face.src, `${face.family} must be self-hosted`).toMatch(/^url\(['"]?\/fonts\/[\w.-]+\.woff2['"]?\)/);
      const file = /url\(['"]?(\/fonts\/[\w.-]+\.woff2)['"]?\)/.exec(face.src)?.[1] ?? '';
      expect(
        shippedFontNames.has(file),
        `${face.family} references a woff2 that is not in public/fonts`,
      ).toBe(true);
      // A variable range, so the whole weight axis stays available.
      expect(face.weight, `${face.family} must expose a weight range`).toMatch(/^\d+ \d+$/);
    }
  });

  it('the editor font is self-hosted and preloaded, with no remote font origin left', () => {
    renderEditor();
    const file = `/fonts/${editorPrimaryFamily().toLowerCase().replace(/\s+/g, '-')}-latin.woff2`;

    for (const [name, markup] of [
      ['index.html', mainHtml],
      ['agent.html', agentHtml],
    ] as const) {
      expect(markup, `${name} must not fetch a remote font`).not.toMatch(/fonts\.(googleapis|gstatic)\.com/);
      // Preload is what makes `font-display: block` safe: the face is in the
      // FontFaceSet before the first editor mounts, so monaco never measures
      // the fallback in the first place.
      expect(markup, `${name} must preload the editor face`).toContain(`href="${file}"`);
      expect(markup, `${name} must preload the UI face`).toContain('href="/fonts/inter-latin.woff2"');
    }

    expect(indexCss, 'index.css must not @import a remote font').not.toMatch(/@import\s+url\(['"]?https?:/);
  });
});

/* --------------------------------------------------------------------------- */

/**
 * The restored-tab reveal regression.
 *
 * SlidePanelViewer keeps every tab's editor mounted under `display: none`, so
 * an inactive tab's host is 0x0 and monaco lays the editor out as an empty
 * viewport. monaco never revisits that on its own: `automaticLayout` listens
 * for WINDOW resizes, and flipping an ancestor's `display` is not one. The
 * ResizeObserver does see the 0 -> non-zero jump, so that is where the repair
 * has to live.
 *
 * The trap the previous fix fell into is that `layout()` is not the whole
 * repair. monaco caches one `fontInfo` and it - not the host box - is what
 * every view line's vertical offset and every glyph's advance are computed
 * from. `layout()` re-reads the box and leaves that cache alone; only
 * `remeasureFonts()` re-reads it, and it re-reads it FROM THE LIVE HOST, so a
 * re-measure issued while the host is still 0x0 reproduces the degenerate
 * numbers. Hence the double frame before the re-measure: the observer callback
 * can land before the `display: flex` flip has committed.
 *
 * The invariant, then: while the host is 0x0 nothing may be reported as
 * measured, and on the reveal the view line height must come back equal to the
 * configured one — `getTopForLineNumber(20) - getTopForLineNumber(1)` being
 * nineteen view line heights.
 */
describe('a tab revealed from display:none recovers its metrics', () => {
  const LINE_HEIGHT = h.configuredLineHeight;

  function viewLineHeight(editor: MockEditor): number {
    return (editor.getTopForLineNumber(20) - editor.getTopForLineNumber(1)) / 19;
  }

  beforeEach(() => {
    installControllableRO();
  });

  it('measures nothing at 0x0, then restores the configured line height on the reveal', async () => {
    render(<MonacoEditor path={PATH} name="thing.ts" content={TALL_FILE} />);
    const editor = mountedEditor();
    const observer = ControllableRO.last;
    if (!observer) throw new Error('the surface did not observe its host');

    // Mounted into a `display: none` pane: the host measures nothing, and the
    // editor is born with degenerate metrics that every view line inherits.
    setHostSize(0, 0);
    await act(async () => {
      observer.fire(0, 0);
    });
    expect(viewLineHeight(editor)).toBe(0);
    expect(editor.layout).not.toHaveBeenCalled();
    expect(h.remeasureFonts).not.toHaveBeenCalled();

    // The reveal: the ancestor flips to `display: flex` and the host gains a box.
    setHostSize(820, 560);
    editor.layout.mockClear();
    await act(async () => {
      observer.fire(820, 560);
      await flushReveal();
    });

    // The layout is re-read, and so are the metrics the layout is derived from.
    expect(editor.layout).toHaveBeenCalled();
    expect(h.remeasureFonts).toHaveBeenCalled();
    expect(viewLineHeight(editor)).toBe(LINE_HEIGHT);
    expect(editor.getTopForLineNumber(20) - editor.getTopForLineNumber(1)).toBe(19 * LINE_HEIGHT);
    // The model was never in doubt - only the view was, which is why the
    // minimap kept drawing all 537 lines while the canvas did not.
    expect(editor.getContentHeight()).toBe(40 * LINE_HEIGHT);
  });

  it('a re-measure that lands while the host is still 0x0 does not count as settled', async () => {
    // The real ordering: `document.fonts.ready` has already resolved for the
    // app, so its one-shot `.then` fires a microtask after mount - while the
    // tab is still hidden. That re-measure is not a fix, and the surface must
    // not let it stand in for one.
    const fonts = installFontFaceSet();
    render(<MonacoEditor path={PATH} name="thing.ts" content={TALL_FILE} />);
    const editor = mountedEditor();
    const observer = ControllableRO.last;
    if (!observer) throw new Error('the surface did not observe its host');

    setHostSize(0, 0);
    await act(async () => {
      fonts.settle();
      await fonts.ready;
      observer.fire(0, 0);
    });
    expect(h.remeasureFonts).toHaveBeenCalled();
    expect(viewLineHeight(editor)).toBe(0);

    setHostSize(820, 560);
    await act(async () => {
      observer.fire(820, 560);
      await flushReveal();
    });
    expect(viewLineHeight(editor)).toBe(LINE_HEIGHT);
  });

  it('a plain resize still only re-lays-out, and never re-measures', async () => {
    // The 0 -> non-zero jump is the only reveal. Every other resize already had
    // working metrics, and a re-measure there is pure cost.
    render(<MonacoEditor path={PATH} name="thing.ts" content={TALL_FILE} />);
    const editor = mountedEditor();
    const observer = ControllableRO.last;
    if (!observer) throw new Error('the surface did not observe its host');

    setHostSize(820, 560);
    await act(async () => {
      observer.fire(820, 560);      // the first observation: 0 -> non-zero
      await flushReveal();
    });
    editor.layout.mockClear();
    h.remeasureFonts.mockClear();

    setHostSize(640, 400);
    await act(async () => {
      observer.fire(640, 400);
      await flushReveal();
    });
    expect(editor.layout).toHaveBeenCalled();
    expect(h.remeasureFonts).not.toHaveBeenCalled();
  });

  it('the observer keeps firing after the tab is gone without touching the dead editor', async () => {
    render(<MonacoEditor path={PATH} name="thing.ts" content={TALL_FILE} />);
    const editor = mountedEditor();
    const observer = ControllableRO.last;
    if (!observer) throw new Error('the surface did not observe its host');

    setHostSize(820, 560);
    editor.layout.mockClear();
    cleanup();
    editor.layout.mockClear();

    // A ResizeObserver outlives the element it watched, and the panel closes
    // tabs without unmounting the observer. A disposed editor's `getModel()` is
    // null, so this is the only guard between the callback and monaco's
    // "Cannot read properties of undefined (reading 'handleResize')".
    editor.getModel = () => null as unknown as ReturnType<typeof editor.getModel>;
    await act(async () => {
      observer.fire(400, 300);
      await flushReveal();
    });

    expect(editor.layout).not.toHaveBeenCalled();
    expect(h.remeasureFonts).not.toHaveBeenCalled();
  });
});

/* --------------------------------------------------------------------------- */

/**
 * The one-editor refactor.
 *
 * A pane used to mount one editor PER TAB and hide all but the active one with
 * `display: none`. That arrangement is the root cause of the collapsed-view
 * report: monaco measures its font metrics once, at creation, and an editor
 * created in a 0x0 host inherits a degenerate `fontInfo` that `layout()` cannot
 * repair. A hidden tab is therefore not a thing that may exist at all.
 *
 * The pane now holds exactly ONE editor and changes its `path`, which is the
 * library's model-registry key, so the swap is a `setModel()` and each tab's
 * buffer is a model the registry keeps. Everything that used to be carried by
 * "the other tab's editor was still mounted" now has to be carried by
 * something else, and these tests say what:
 *
 *  1. one editor for N tabs, and a tab change moves `path` — not the mount;
 *  2. an A -> B -> A round trip returns each tab to its own buffer, caret,
 *     scroll and dirty flag;
 *  3. a swap NEVER re-seeds a model that already holds unsaved edits - the
 *     `defaultValue` seeding rule, and the one that would silently destroy
 *     work if it broke;
 *  4. no editor is ever created inside a `display: none` ancestor;
 *  5. the ResizeObserver still refuses to touch a dead editor.
 */
const TEXT_A = 'export const a = 1;';
const TEXT_B = 'export const b = 2;';

interface ViewStateShape {
  scrollTop?: number;
  cursorState?: { position?: { lineNumber: number; column: number } }[];
}

/** Two text tabs in one pane, A active - the shape every test below starts from. */
function openTwoTextTabs() {
  storeState.slidePanelTabs = [
    { path: PATH, name: 'thing.ts', kind: 'text', content: TEXT_A },
    { path: PATH_B, name: 'other.ts', kind: 'text', content: TEXT_B },
  ];
  storeState.slidePanelActiveTab = PATH;
  storeState.slidePanes = [{ id: 'main', tabs: [PATH, PATH_B], active: PATH }];
  h.emit();
}

/** Click a tab in the tab strip. */
function activateTab(path: string) {
  act(() => {
    storeState.setActiveInPane('main', path);
  });
}

function editorHosts(root: ParentNode): HTMLElement[] {
  return Array.from(root.querySelectorAll('[data-testid="monaco-host"]'));
}

/** The nearest ancestor hidden by an inline `display: none`, if there is one.
 *  Production hides a tab with an inline style and nothing else, so the inline
 *  chain is the whole surface to check. */
function hiddenAncestorOf(el: HTMLElement): HTMLElement | null {
  for (let node = el.parentElement; node; node = node.parentElement) {
    if (node.style.display === 'none') return node;
  }
  return null;
}

/** The localStorage view-state record the surface writes for one path - the
 *  half of its own view-state bookkeeping that outlives the process. */
function persistedViewState(path: string): ViewStateShape | null {
  const raw = localStorage.getItem(`haru-monaco-viewstate:${path}`);
  if (!raw) return null;
  return (JSON.parse(raw) as { state?: ViewStateShape }).state ?? null;
}

describe('one editor, N tabs', () => {
  it('mounts a single editor and swaps the path as the tab changes', () => {
    openTwoTextTabs();
    render(<SlidePanelViewer />);

    // ONE editor for the pane, not one per tab.
    expect(editorHosts(document)).toHaveLength(1);
    expect(h.editors).toHaveLength(1);
    expect(h.create).toHaveBeenCalledTimes(1);
    // The `path` prop is the model-registry key, i.e. the URI, not the raw path.
    expect(h.editorPaths).toEqual([URI]);
    const editor = mountedEditor();
    expect(editor.getModel()).toBe(modelFor(URI));

    activateTab(PATH_B);

    // Still exactly one, and it is the SAME instance: the tab change moved the
    // `path` prop, it did not mount a second editor or tear the first one down.
    expect(editorHosts(document)).toHaveLength(1);
    expect(h.editors).toHaveLength(1);
    expect(mountedEditor()).toBe(editor);
    expect(h.create).toHaveBeenCalledTimes(1);
    // The path sequence is the whole story: A, then B, with no second A.
    expect(h.editorPaths).toEqual([URI, URI_B]);
    expect(editor.getModel()).toBe(modelFor(URI_B));
  });

  it('a third tab still reuses the same editor - the mount count tracks panes, not tabs', () => {
    const third = 'C:/p/src/third.ts';
    const uriThird = 'file:///C:/p/src/third.ts';
    openTwoTextTabs();
    storeState.slidePanelTabs = [
      ...storeState.slidePanelTabs,
      { path: third, name: 'third.ts', kind: 'text', content: 'export const c = 3;' },
    ];
    storeState.slidePanes = [{ id: 'main', tabs: [PATH, PATH_B, third], active: PATH }];
    h.emit();
    const { container } = render(<SlidePanelViewer />);
    const editor = mountedEditor();

    activateTab(third);
    activateTab(PATH_B);
    activateTab(PATH);

    expect(h.editors).toHaveLength(1);
    expect(h.create).toHaveBeenCalledTimes(1);
    expect(mountedEditor()).toBe(editor);
    expect(h.editorPaths).toEqual([URI, uriThird, URI_B, URI]);
    expect(editorHosts(container)).toHaveLength(1);
  });
});

describe('a tab round trip through the model swap', () => {
  it('A -> B -> A returns each tab to its own buffer, caret, scroll and dirty flag', () => {
    const view = renderEditor();
    const editor = mountedEditor();
    const modelA = modelFor(URI);

    // A: an unsaved edit, the caret inside it, and a scrolled viewport.
    act(() => { typeTextInEditor('A edited by hand'); });
    act(() => { moveCursor(7, 3); });
    act(() => { scrollEditorTo(120); });

    renderEditorFor(view, PATH_B, 'other.ts', TEXT_B);

    // A's view state was saved under A, in BOTH of the two key spaces the swap
    // writes to: the library's in-memory cache, keyed by the `<Editor path>`
    // prop (the URI), and the surface's own record + localStorage key, keyed by
    // the raw file path.
    const savedA = h.viewStates.get(URI) as ViewStateShape | undefined;
    expect(savedA?.scrollTop).toBe(120);
    expect(savedA?.cursorState?.[0]?.position).toEqual({ lineNumber: 7, column: 3 });
    expect(persistedViewState(PATH)?.scrollTop).toBe(120);
    expect(useEditorTabStore.getState().editorTabs[PATH]?.view)
      .toEqual({ line: 7, column: 3, scrollTop: 120 });

    // B: its own edit and its own caret, so the round trip has two states to
    // keep apart rather than one.
    act(() => { typeTextInEditor('B edited by hand'); });
    act(() => { moveCursor(2, 5); });

    renderEditorFor(view, PATH, 'thing.ts', TEXT_A);

    // B's state was saved on the way out, A's was restored on the way in.
    const savedB = h.viewStates.get(URI_B) as ViewStateShape | undefined;
    expect(savedB?.cursorState?.[0]?.position).toEqual({ lineNumber: 2, column: 5 });
    expect(editor.getPosition()).toEqual({ lineNumber: 7, column: 3 });
    expect(editor.getScrollTop()).toBe(120);

    // Both buffers are exactly what the user left behind, and A's model is the
    // instance the registry created the first time: a swap re-attaches.
    expect(modelFor(URI)).toBe(modelA);
    expect(modelA.getValue()).toBe('A edited by hand');
    expect(modelFor(URI_B).getValue()).toBe('B edited by hand');

    // The dirty flag is per FILE, in both stores, and the swap did not leak it.
    expect(storeState.dirtyFiles).toEqual(expect.arrayContaining([PATH, PATH_B]));
    expect(useEditorTabStore.getState().editorTabs[PATH]?.dirty).toBe(true);
    expect(useEditorTabStore.getState().editorTabs[PATH_B]?.dirty).toBe(true);
    // …and the surface is bound to A again.
    expect(editor.getModel()).toBe(modelA);
  });
});

describe('a model swap never re-seeds the buffer', () => {
  it('leaves an unsaved buffer byte-for-byte alone across a round trip', () => {
    const view = renderEditor();
    const modelA = modelFor(URI);
    act(() => { typeTextInEditor('A edited by hand'); });
    // Every write to A from here on would be a re-seed.
    const writesAfterTheUsersEdit = [...modelA.setValueCalls];

    // The store still holds the ORIGINAL text for A (the hot-exit debounce has
    // not run), so a seeding pass has something plausible to write over the top
    // of the user's work.
    renderEditorFor(view, PATH_B, 'other.ts', TEXT_B);

    // B really was seeded - at CREATION, as monaco's `createModel(value, …)`
    // constructor argument, which is why it records no `setValue`. That is what
    // makes the assertion at the end of this test non-vacuous: text in this
    // harness can only arrive through the creation path or through a write.
    expect(modelFor(URI_B).getValue()).toBe(TEXT_B);
    expect(modelFor(URI_B).setValueCalls).toEqual([]);

    renderEditorFor(view, PATH, 'thing.ts', TEXT_A);

    // Same model, same text, and no `setValue` reached it after the user's own
    // edit in either direction.
    expect(mountedEditor().getModel()).toBe(modelA);
    expect(modelA.getValue()).toBe('A edited by hand');
    expect(modelA.setValueCalls).toEqual(writesAfterTheUsersEdit);
  });
});

describe('no editor is ever created inside a display: none ancestor', () => {
  it('reuses one visible host per pane, with no hidden editor behind the tabs', () => {
    openTwoTextTabs();
    const { container } = render(<SlidePanelViewer />);

    const hostOnA = editorHosts(container)[0];
    expect(hostOnA).toBeDefined();

    for (const path of [PATH_B, PATH, PATH_B]) {
      activateTab(path);
      const hosts = editorHosts(container);

      // A hidden TAB is not a thing that may exist: one host in the pane, and
      // it is the same DOM node the previous tab was using.
      expect(hosts).toHaveLength(1);
      expect(hosts[0]).toBe(hostOnA);
      expect(container.querySelectorAll('.haru-editor-tab')).toHaveLength(1);

      for (const host of hosts) {
        expect(
          hiddenAncestorOf(host),
          `the editor for ${path} is inside a display: none ancestor`,
        ).toBeNull();
      }
      // The slot itself is visible too, not just the host inside it.
      const slot = hostOnA.closest('.haru-editor-tab') as HTMLElement;
      expect(slot.style.display).not.toBe('none');
    }
  });
});

describe('the ResizeObserver outlives the editor it watches', () => {
  beforeEach(() => {
    installControllableRO();
  });

  it('ignores an observation whose editor is gone - model null, or model disposed', async () => {
    openTwoTextTabs();
    render(<SlidePanelViewer />);
    const editor = mountedEditor();
    const observer = ControllableRO.last;
    if (!observer) throw new Error('the surface did not observe its host');

    // A live observation first, so "nothing happened" below cannot be a lie
    // about a callback that never runs.
    setHostSize(820, 560);
    await act(async () => {
      observer.fire(820, 560);
      await flushReveal();
    });
    expect(editor.layout).toHaveBeenCalled();

    // The pane goes away. @monaco-editor/react disposes the editor and monaco
    // leaves a disposed editor's `getModel()` returning null - which is the
    // entire liveness signal. It has to be the MODEL check and only that: there
    // is no `getEditor()` on `ICodeEditor`, and the old `getModel()?.isDisposed()`
    // guard is `undefined` — falsy - for exactly this case, so it let the call
    // fall through onto the dead editor and monaco answered with
    // "Cannot read properties of undefined (reading 'handleResize')".
    cleanup();
    expect(editor.getModel()).toBeNull();
    editor.layout.mockClear();
    h.remeasureFonts.mockClear();

    await act(async () => {
      observer.fire(400, 300);
      await flushReveal();
    });

    expect(editor.layout).not.toHaveBeenCalled();
    expect(h.remeasureFonts).not.toHaveBeenCalled();

    // The other shape of "this editor is gone": `getModel()` still answers, but
    // with a model monaco has already disposed. Same verdict, same guard.
    editor.getModel = () => ({ isDisposed: () => true }) as unknown as ReturnType<typeof editor.getModel>;
    await act(async () => {
      observer.fire(640, 400);
      await flushReveal();
    });

    expect(editor.layout).not.toHaveBeenCalled();
    expect(h.remeasureFonts).not.toHaveBeenCalled();
  });
});

/* --------------------------------------------------------------------------- */

/**
 * The mount ORDER, as production runs it.
 *
 * @monaco-editor/react calls `onMount` from the `.then()` of `loader.init()`,
 * so the editor does not exist while the mounting render's effects run. A
 * synchronous stand-in hides that: any surface logic that reads the editor
 * instance from a MOUNT effect finds it in tests and `null` in the app, and
 * every assertion about the rest of the mount passes while the feature is dead
 * in production.
 *
 * `h.asyncMount` makes the stand-in faithful, and these are the tests that pin
 * what has to be true when it is. Each one names the production consequence of
 * getting it wrong, because "it worked in the test" is exactly the failure being
 * guarded against.
 */
describe('the mount order production actually has', () => {
  beforeEach(() => {
    h.asyncMount = true;
  });

  it('registers the editor with the agent-decorations registry on mount', async () => {
    renderEditor();
    // The editor exists only now - after the commit's effects.
    await act(async () => { await Promise.resolve(); });
    const editor = mountedEditor();
    editor.updateOptions.mockClear();

    applyAgentLock(PATH, 'run-1');
    // A lock can only turn the buffer read-only through an editor the registry
    // knows about. With no editor registered on mount, `registerEditor` never
    // ran and the harness wrote to a file the agent was actively rewriting.
    expect(editor.updateOptions).toHaveBeenCalledWith({ readOnly: true });

    clearAgentLock(PATH);
    expect(editor.updateOptions).toHaveBeenCalledWith({ readOnly: false });
  });

  it('subscribes to the model swap from mount, not from a mount effect', async () => {
    const view = renderEditor();
    await act(async () => { await Promise.resolve(); });
    act(() => { typeTextInEditor('edited'); });
    act(() => { moveCursor(4, 2); });

    renderEditorFor(view, PATH_B, 'other.ts', TEXT_B);

    // The swap handler is what saves the outgoing file's view state before
    // setModel replaces it. Registered from a mount effect it would have seen a
    // null editor and silently never subscribed, so no tab would ever have
    // carried its cursor across a switch in the real app.
    expect(persistedViewState(PATH)).not.toBeNull();
    expect(persistedViewState(PATH)?.cursorState?.[0]?.position).toEqual({ lineNumber: 4, column: 2 });
  });

  it('paints the breakpoints of the file bound at mount', async () => {
    h.debug.breakpoints[PATH.replace(/\\/g, '/')] = [{ line: 0, enabled: true }];
    renderEditor();
    await act(async () => { await Promise.resolve(); });

    // The collections are created in handleMount, so a paint from a mount
    // effect would have found none to paint into and every breakpoint would stay
    // invisible until the user happened to toggle one.
    const collection = h.decorationCollections[1];
    expect(collection.set).toHaveBeenCalled();
    const deltas = lastArg<{ options: { glyphMarginClassName: string } }[]>(collection.set.mock.calls as unknown[][]);
    expect(deltas?.[0]?.options.glyphMarginClassName).toBe('haru-bp-glyph');
  });
});

/* --------------------------------------------------------------------------- */

/**
 * The diff view.
 *
 * The rule being tested is the one the whole one-editor refactor turned on: a
 * second monaco view model must never exist behind a `display: none` ancestor,
 * because it is born in a 0x0 host with font metrics `layout()` cannot repair.
 * The diff therefore REPLACES the file editor in the one visible host, and the
 * unsaved buffer survives the round trip through monaco's model registry rather
 * than through anything this component remembers.
 */
describe('the diff is a mode of the one editor, not a second editor', () => {
  const BUFFER = 'one\ntwo\nthree\nfour\nfive';
  const HEAD = 'one\ntwo\nTHREE\nfour\nfive';
  const UNSTAGED = [
    '-- unstaged ------------------------------',
    '@@ -1,5 +1,5 @@',
    ' one',
    ' two',
    '-THREE',
    '+three',
    ' four',
    ' five',
  ];

  function renderMultiline() {
    return render(<MonacoEditor path={PATH} name="thing.ts" content={BUFFER} />);
  }

  function useDiffPayload(payload: string[] = UNSTAGED) {
    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockResolvedValue(payload);
  }

  async function openTheDiff() {
    await act(async () => {
      fireEvent.click(screen.getByTestId('haru-diff-toggle'));
      await Promise.resolve();
      await Promise.resolve();
    });
  }

  function diffEditorOptions(): Record<string, unknown> {
    expect(h.createDiffEditor).toHaveBeenCalledTimes(1);
    return h.createDiffEditor.mock.calls[0][1] as Record<string, unknown>;
  }

  it('replaces the file editor in the same host - never a second hidden one', async () => {
    renderMultiline();
    useDiffPayload();
    const firstEditor = mountedEditor();

    await openTheDiff();

    // The file editor is UNMOUNTED, not hidden: no second host exists at all,
    // and the one that does is in the same visible box.
    expect(screen.queryAllByTestId('monaco-host')).toHaveLength(0);
    const diffHost = screen.getByTestId('monaco-diff-host');
    expect(hiddenAncestorOf(diffHost as HTMLElement)).toBeNull();
    // …and the instance it replaced is genuinely gone, not merely invisible.
    expect(firstEditor.getModel()).toBeNull();
  });

  it('keeps the diff models off the file:// registry keys', async () => {
    renderMultiline();
    useDiffPayload();
    await openTheDiff();

    // monaco's model registry is keyed by URI and shared with the file editor,
    // so a diff model on the file's own `file://` URI would either alias the
    // live buffer or be disposed out from under it.
    expect(h.diffModelPaths).toEqual([
      `haru-diff://head/${encodeURIComponent(PATH)} -> haru-diff://work/${encodeURIComponent(PATH)}`,
    ]);
    // …and the file's model is still exactly where it was.
    expect(h.models.has(URI)).toBe(true);
  });

  it('is a real diff editor: read-only, themed from the HARU theme, split by default', async () => {
    renderMultiline();
    useDiffPayload();
    await openTheDiff();

    const options = diffEditorOptions();
    // The theme NAME is monacoSetup's, and that theme already carries every
    // `diffEditor.*` rule from --accent/--info over --bg-base, so there is no
    // second palette here to keep in step across the themes.
    //
    // The id is content-addressed: `haru-<app theme>-<palette hash>`. A version
    // counter would rename the same palette on every apply; this contract says
    // the id names the theme it paints and is stable while that theme is.
    const themeNames = h.setTheme.mock.calls.map((call) => String(call[0]));
    expect(themeNames.length).toBeGreaterThan(0);
    const applied = themeNames[themeNames.length - 1];
    const themeClass = [...document.documentElement.classList].find((c) => c.startsWith('theme-'));
    const appTheme = themeClass ? themeClass.slice('theme-'.length) : 'mode-';
    expect(applied).toMatch(/^haru-[a-z0-9-]+-[a-z0-9]+$/);
    expect(applied).not.toMatch(/^haru-static-/);
    expect(applied.startsWith(`haru-${appTheme}`)).toBe(true);
    // Same palette, same id - never a fresh name per application.
    expect(new Set(themeNames).size, 'one palette produced several theme ids').toBe(1);
    expect(options.readOnly).toBe(true);
    expect(options.originalEditable).toBe(false);
    expect(options.renderSideBySide).toBe(true);
    // A diff must not re-flow into one column under a drag: the toolbar's
    // layout toggle is the only thing that should change it.
    expect(options.renderSideBySideInlineBreakpoint).toBe(0);
    expect(options.automaticLayout).toBe(true);
    // The two texts are the recovered HEAD and the buffer - the whole reason
    // this component exists, so they are asserted rather than assumed. Read
    // through monaco's own registry, which is where the two models landed.
    const headUri = `haru-diff://head/${encodeURIComponent(PATH)}`;
    const workUri = `haru-diff://work/${encodeURIComponent(PATH)}`;
    expect(modelFor(headUri).getValue()).toBe(HEAD);
    expect(modelFor(workUri).getValue()).toBe(BUFFER);
  });

  it('lays the two sides out side by side or unified, from the toolbar', async () => {
    renderMultiline();
    useDiffPayload();
    await openTheDiff();

    const diff = h.diffEditors[h.diffEditors.length - 1] as {
      updateOptions: ReturnType<typeof vi.fn>;
    };
    act(() => {
      fireEvent.click(screen.getByLabelText('Unified'));
    });
    expect(diff.updateOptions).toHaveBeenCalled();
    expect(lastArg<Record<string, unknown>>(diff.updateOptions.mock.calls as unknown[][]))
      .toMatchObject({ renderSideBySide: false });

    act(() => {
      fireEvent.click(screen.getByLabelText('Side by side'));
    });
    expect(lastArg<Record<string, unknown>>(diff.updateOptions.mock.calls as unknown[][]))
      .toMatchObject({ renderSideBySide: true });
  });

  it('carries an unsaved buffer through the round trip byte for byte', async () => {
    const view = renderMultiline();
    useDiffPayload();
    (readFile as unknown as ReturnType<typeof vi.fn>).mockResolvedValue(BUFFER);
    const model = modelFor(URI);
    act(() => { typeTextInEditor('one\ntwo\nedited by hand\nfour\nfive'); });
    // Every write to this model from here on would be a re-seed.
    const writesAfterTheUsersEdit = [...model.setValueCalls];

    await openTheDiff();
    // The diff cannot reverse-patch a buffer git never saw, so it falls back to
    // the file on disk - and says so, rather than presenting the buffer's text
    // as if it were committed.
    expect(screen.getByTestId('haru-diff-chip')).toBeInTheDocument();
    expect(screen.getByText('unsaved changes not shown')).toBeInTheDocument();

    act(() => {
      fireEvent.click(screen.getByTestId('haru-diff-toggle'));
    });

    // Back on the file editor, and the same model instance with the user's text.
    expect(screen.getAllByTestId('monaco-host')).toHaveLength(1);
    expect(mountedEditor().getModel()).toBe(model);
    expect(model.getValue()).toBe('one\ntwo\nedited by hand\nfour\nfive');
    expect(useEditorTabStore.getState().editorTabs[PATH]?.dirty).toBe(true);
    // Nothing re-seeded it on the way back: `keepCurrentModel` means the model
    // was never disposed, so the library's get-or-create returned it as is.
    expect(model.setValueCalls).toEqual(writesAfterTheUsersEdit);
    void view;
  });

  it('never hands the agent-decorations registry a disposed editor', async () => {
    renderMultiline();
    useDiffPayload();
    const editor = mountedEditor();
    applyAgentLock(PATH, 'run-1');
    // The lock paints its own decoration; from here on, any call would be the
    // release reaching for an editor it should no longer know about.
    editor.deltaDecorations.mockClear();

    await openTheDiff();
    expect(editor.getModel()).toBeNull();

    // The registry outlives the surface and calls into every instance it holds
    // when a lock is released. An instance that was never handed back is a
    // `deltaDecorations` call on a disposed editor - monaco's "Cannot read
    // properties of undefined", from a keypress rather than from a mount.
    expect(() => clearAgentLock(PATH)).not.toThrow();
    expect(editor.deltaDecorations).not.toHaveBeenCalled();
  });

  it('leaves the editor alone when the file matches the last commit', async () => {
    renderMultiline();
    useDiffPayload(["No diff - file may be untracked. Use 'git add' to stage."]);
    storeState.addNotification.mockClear();

    await openTheDiff();

    expect(screen.queryByTestId('monaco-diff-host')).toBeNull();
    expect(screen.getAllByTestId('monaco-host')).toHaveLength(1);
    // The buffer is untouched: a request that cannot be answered must never
    // blank the editor on its way to reporting why.
    expect(mountedEditor().getValue()).toBe(BUFFER);
    expect(String(lastNotification()[0])).toMatch(/matches the last commit/);
  });

  it('leaves the diff on a tab change instead of carrying it to another file', async () => {
    const view = renderMultiline();
    useDiffPayload();
    await openTheDiff();
    expect(screen.queryByTestId('monaco-diff-host')).not.toBeNull();

    renderEditorFor(view, PATH_B, 'other.ts', TEXT_B);

    // The session carries the path it was opened for, so a tab change drops out
    // of the diff BY COMPARISON in the same render that swaps the model - no
    // effect that could land a frame late and blank the incoming tab.
    expect(screen.queryByTestId('monaco-diff-host')).toBeNull();
    expect(screen.getAllByTestId('monaco-host')).toHaveLength(1);
  });

  it('is reachable from the context menu', async () => {
    renderMultiline();
    useDiffPayload();
    const editor = mountedEditor();

    act(() => {
      for (const cb of editor.contextMenuListeners) {
        cb({ event: { preventDefault: vi.fn(), browserEvent: { clientX: 20, clientY: 20 }, posx: 20, posy: 20 } });
      }
    });
    await act(async () => { await Promise.resolve(); });
    await act(async () => {
      fireEvent.click(document.querySelector('[data-menu-key="toggle-diff"]') as HTMLElement);
      await Promise.resolve();
      await Promise.resolve();
    });

    // One menu entry, and it opens the diff in the pane the menu was opened in.
    expect(screen.queryByTestId('monaco-diff-host')).not.toBeNull();
    // Opening the diff unmounts the editor this menu came from, and took the
    // menu with it - which is why the entry is one-way by construction.
    expect(document.querySelector('.haru-editor-menu')).toBeNull();
  });
});

/* --------------------------------------------------------------------------- */

describe('changed lines are marked from git, not from a guess', () => {
  const BUFFER = 'one\ntwo\nthree\nfour\nfive';
  const PAYLOAD = [
    '-- unstaged ------------------------------',
    '@@ -1,5 +1,5 @@',
    ' one',
    ' two',
    '-THREE',
    '+three',
    '+three-and-a-half',
    ' four',
    ' five',
  ];

  function renderMarkable() {
    return render(<MonacoEditor path={PATH} name="thing.ts" content={BUFFER} />);
  }

  /** The first working-tree read happens on a debounce, so a test that wants
   *  the answer has to wait for the timer rather than for a microtask. */
  async function settleGit(ms = 800) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, ms));
    });
  }

  it('asks git once, and marks the lines the last commit does not have', async () => {
    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockResolvedValue(PAYLOAD);
    renderMarkable();
    await settleGit();

    expect(gitDiff).toHaveBeenCalledWith('C:/p', PATH);
    // Collections are created in mount order: blame, breakpoints, changed lines.
    const changed = h.decorationCollections[2];
    expect(changed.set).toHaveBeenCalled();
    const deltas = lastArg<{
      range: { startLineNumber: number };
      options: { className: string; lineNumberClassName: string; linesDecorationsClassName: string };
    }[]>(changed.set.mock.calls as unknown[][]) ?? [];
    // Line 3 was rewritten and line 4 is new, and a line that is both an
    // addition and a deletion anchor is an EDIT - one wash, never two stacked.
    expect(deltas.map((d) => d.range.startLineNumber)).toEqual([3, 4]);
    expect(deltas.every((d) => d.options.className === 'haru-changed-line')).toBe(true);
    // The marks are CSS classes, never monaco colours: a colour captured under
    // one theme survives all sixteen.
    expect(deltas.every((d) => d.options.lineNumberClassName === 'haru-changed-line-number')).toBe(true);
    expect(deltas.every((d) => d.options.linesDecorationsClassName === 'haru-changed-line-band')).toBe(true);

    // And the header says the same thing in words.
    expect(screen.getByTestId('haru-changed-count').textContent).toBe('+2-0');
  });

  it('marks a pure deletion on the line where the gap opens', async () => {
    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockResolvedValue([
      '-- unstaged ------------------------------',
      '@@ -1,5 +1,4 @@',
      ' one',
      ' two',
      ' three',
      '-FOUR',
      ' four',
      ' five',
    ]);
    renderMarkable();
    await settleGit();

    const deltas = lastArg<{
      range: { startLineNumber: number };
      options: { className: string };
    }[]>(h.decorationCollections[2].set.mock.calls as unknown[][]) ?? [];
    // A deletion has no line of its own in the new document, so without an
    // anchor a removed block would leave no trace at all.
    expect(deltas.map((d) => d.range.startLineNumber)).toEqual([4]);
    expect(deltas[0].options.className).toBe('haru-changed-line-removed');
  });

  it('re-reads the working tree when the harness writes the file', async () => {
    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockResolvedValue([
      "No diff - file may be untracked. Use 'git add' to stage.",
    ]);
    // `editorHarnessSync` answers the same event by reading the file and pushing
    // it into the model when the buffer is clean - so a harness write arrives as
    // BOTH a buffer update and a "the disk moved" signal, and the marks have to
    // follow it.
    (invoke as unknown as ReturnType<typeof vi.fn>).mockImplementation(
      async (cmd: string) => (cmd === 'read_file' ? BUFFER : undefined),
    );
    renderMarkable();
    await settleGit();
    expect(screen.queryByTestId('haru-changed-count')).toBeNull();
    const before = (gitDiff as unknown as ReturnType<typeof vi.fn>).mock.calls.length;

    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockResolvedValue(PAYLOAD);
    await act(async () => {
      globalEventBus.emit('agent-stream:file_changed', { path: PATH, action: 'agent_write' });
      await new Promise((resolve) => setTimeout(resolve, 500));
    });

    // An agent write is the second thing that moves the disk under an open
    // editor; a save is the first. Both re-derive the marks, and neither is a
    // timer that fires on its own.
    expect((gitDiff as unknown as ReturnType<typeof vi.fn>).mock.calls.length).toBeGreaterThan(before);
    expect(screen.getByTestId('haru-changed-count').textContent).toBe('+2-0');
  });

  it('ignores a harness write to some other file', async () => {
    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockResolvedValue([
      "No diff - file may be untracked. Use 'git add' to stage.",
    ]);
    renderMarkable();
    await settleGit();
    const before = (gitDiff as unknown as ReturnType<typeof vi.fn>).mock.calls.length;

    await act(async () => {
      globalEventBus.emit('agent-stream:file_changed', { path: 'C:/p/src/somewhere-else.ts' });
      await new Promise((resolve) => setTimeout(resolve, 500));
    });

    expect((gitDiff as unknown as ReturnType<typeof vi.fn>).mock.calls.length).toBe(before);
  });

  it('marks nothing, and says nothing, outside a repository', async () => {
    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockRejectedValue(new Error('not a git repository'));
    renderMarkable();
    await settleGit();

    expect(screen.queryByTestId('haru-changed-count')).toBeNull();
    // A file the user only wants to read must not be interrupted by the absence
    // of a repo.
    expect(storeState.addNotification).not.toHaveBeenCalled();
  });
});

/* --------------------------------------------------------------------------- */

describe('find all references', () => {
  const PATH_C = 'C:/p/src/third.ts';
  const BUFFER = 'export const a = 1;';
  const REFERENCES = [
    { uri: URI, range: { start: { line: 0, character: 12 } } },
    { uri: `file:///${PATH_C}`, range: { start: { line: 3, character: 4 } } },
    {
      // A LocationLink: the range is on `targetSelectionRange` and the file on
      // `targetUri`. Servers disagree, and both shapes have to read as a hit —
      // and a link's `originSelectionRange` is a range in ANOTHER file, which is
      // never what a user means by a reference.
      targetUri: `file:///${PATH_C}`,
      targetSelectionRange: { start: { line: 8, character: 1 } },
      originSelectionRange: { start: { line: 99, character: 0 } },
    },
  ];

  async function openUsagesFromMenu() {
    const editor = mountedEditor();
    act(() => {
      for (const cb of editor.contextMenuListeners) {
        cb({ event: { preventDefault: vi.fn(), browserEvent: { clientX: 20, clientY: 20 }, posx: 20, posy: 20 } });
      }
    });
    await act(async () => { await Promise.resolve(); });
    await act(async () => {
      fireEvent.click(document.querySelector('[data-menu-key="find-usages"]') as HTMLElement);
      await Promise.resolve();
      await Promise.resolve();
    });
  }

  beforeEach(() => {
    lspClient.getReferences.mockResolvedValue(REFERENCES);
    (readFile as unknown as ReturnType<typeof vi.fn>).mockResolvedValue(BUFFER);
  });

  it('asks the language server once and lists every hit, grouped by file', async () => {
    renderEditor();
    await openUsagesFromMenu();

    // The same call the ReferenceProvider makes, at the same 0-based position.
    expect(lspClient.getReferences).toHaveBeenCalledWith('ts', URI, 0, 0);
    const panel = screen.getByRole('region', { name: /References to x/ });
    expect(within(panel).getByText(/3 references to/)).toBeInTheDocument();
    // One row per hit, each showing its line and the source line it is on.
    expect(panel.querySelectorAll('.haru-usages__hit')).toHaveLength(3);
    expect(within(panel).getByText('1/3')).toBeInTheDocument();
    // The origin file is listed first, so the answer is ordered by relevance and
    // not by whatever order the server happened to walk the project in.
    const files = Array.from(panel.querySelectorAll('.haru-usages__file-name')).map((n) => n.textContent);
    expect(files[0]).toBe('…/src/thing.ts');
  });

  it('opens a hit the way the rest of the app navigates: a tab, then a jump', async () => {
    renderEditor();
    await openUsagesFromMenu();
    const panel = screen.getByRole('region', { name: /References to/ });
    const rows = Array.from(panel.querySelectorAll<HTMLElement>('.haru-usages__hit'));
    const gotos: unknown[] = [];
    const onGoto = (e: Event) => gotos.push((e as CustomEvent).detail);
    window.addEventListener('haru:goto-line', onGoto);

    await act(async () => {
      fireEvent.click(rows[1]);
      await Promise.resolve();
    });

    // A hit in a file that is not open: the tab comes first, then the position,
    // which is the order the Problems panel uses too.
    expect(storeState.openSlidePanel).toHaveBeenCalledWith(PATH_C);
    expect(gotos).toEqual([{ path: PATH_C, line: 4, column: 5 }]);
    window.removeEventListener('haru:goto-line', onGoto);
  });

  it('says the server did not answer, rather than that there are none', async () => {
    lspClient.getReferences.mockRejectedValue(new Error('server not running'));
    renderEditor();
    await openUsagesFromMenu();

    const panel = screen.getByRole('region', { name: /References to/ });
    // The difference between "a broken language server" and "a genuinely
    // unreferenced symbol" is the one a user actually needs.
    expect(within(panel).getByText(/not running for this file/)).toBeInTheDocument();
  });

  it('peeks the references on Ctrl+Shift+F12, through monaco’s own command', async () => {
    renderEditor();
    await act(async () => { await Promise.resolve(); });
    const editor = mountedEditor();

    await act(async () => {
      editor.commands.get(KEY_CTRL_SHIFT_F12)?.();
      await Promise.resolve();
      await Promise.resolve();
    });

    // monaco's ReferencesController renders the peek, and the locations it is
    // handed are the ones the list shows - one path, not two, to keep in step.
    const peek = editor.actions.get('editor.action.peekLocations');
    expect(peek?.run).toHaveBeenCalled();
    const args = peek?.run.mock.calls[0] as unknown[];
    expect(args[3]).toBe('peek');
    expect((args[2] as { uri: { toString(): string } }[]).map((l) => l.uri.toString())).toEqual([
      URI,
      `file:///${PATH_C}`,
      `file:///${PATH_C}`,
    ]);
  });

  it('does not peek an empty result - an empty peek widget looks broken', async () => {
    lspClient.getReferences.mockResolvedValue(null);
    renderEditor();
    await act(async () => { await Promise.resolve(); });
    const editor = mountedEditor();
    storeState.addNotification.mockClear();

    await act(async () => {
      editor.commands.get(KEY_CTRL_SHIFT_F12)?.();
      await Promise.resolve();
      await Promise.resolve();
    });

    // Not even asked: an empty peek widget reads as a broken keybinding, so the
    // surface says "no references" instead.
    expect(editor.actions.has('editor.action.peekLocations')).toBe(false);
    expect(String(lastNotification()[0])).toMatch(/No references/);
  });

  it('peeks the definition on F12, from the same provider family', async () => {
    renderEditor();
    await act(async () => { await Promise.resolve(); });
    const editor = mountedEditor();

    act(() => { editor.commands.get(KEY_F12)?.(); });

    expect(editor.actions.get('editor.action.peekDefinition')?.run).toHaveBeenCalled();
  });

  it('peeks from the context menu with the same locations, not an empty widget', async () => {
    renderEditor();
    await act(async () => { await Promise.resolve(); });
    const editor = mountedEditor();

    act(() => {
      for (const cb of editor.contextMenuListeners) {
        cb({ event: { preventDefault: vi.fn(), browserEvent: { clientX: 20, clientY: 20 }, posx: 20, posy: 20 } });
      }
    });
    await act(async () => { await Promise.resolve(); });
    await act(async () => {
      fireEvent.click(document.querySelector('[data-menu-key="peek-references"]') as HTMLElement);
      await Promise.resolve();
      await Promise.resolve();
    });

    // monaco's peek command takes its locations as arguments, so the menu entry
    // has to fetch them exactly as the key does. Running the command bare opens
    // an empty widget, which reads as a broken menu item rather than as an
    // absent answer.
    const peek = editor.actions.get('editor.action.peekLocations');
    expect(peek?.run).toHaveBeenCalled();
    expect((peek?.run.mock.calls[0] as unknown[])[2]).toHaveLength(3);
  });

  it('is reachable from the keyboard, and Escape closes the list before the diff', async () => {
    (gitDiff as unknown as ReturnType<typeof vi.fn>).mockResolvedValue([
      '-- unstaged ------------------------------',
      '@@ -1,1 +1,1 @@',
      ' export const a = 1;',
    ]);
    renderEditor();
    await act(async () => { await Promise.resolve(); });
    const editor = mountedEditor();

    await act(async () => {
      editor.commands.get(KEY_CTRL_SHIFT_K)?.();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByRole('region', { name: /References to/ })).toBeInTheDocument();

    await act(async () => {
      editor.commands.get(KEY_ESCAPE)?.();
    });
    expect(screen.queryByRole('region', { name: /References to/ })).toBeNull();

    // …and the same key opens and then closes the diff.
    await act(async () => {
      editor.commands.get(KEY_CTRL_SHIFT_D)?.();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.queryByTestId('monaco-diff-host')).not.toBeNull();
  });
});

/* --------------------------------------------------------------------------- */

describe('the header survives a narrow pane and a clean <-> dirty edge', () => {
  it('scrolls its controls instead of clipping them', () => {
    renderEditor();
    // A split pane at 15% cannot fit the language chip, the line count, the
    // zoom, the agent banner and four buttons. With every child at
    // `flex-shrink: 0` and no overflow on the row, the save control was simply
    // pushed out of the pane - on a file with unsaved changes, with no way to
    // scroll to it.
    expect(screen.getByTestId('haru-editor-toolbar').style.overflowX).toBe('auto');
  });

  it('keeps the save control mounted whether or not the file is dirty', async () => {
    renderEditor();
    const save = screen.getByTestId('haru-save') as HTMLButtonElement;
    // Always present, and disabled when clean: a conditionally mounted control
    // is a control that MOVES, and its absence is the only escape from an
    // unsaved buffer taken away.
    expect(save).toBeInTheDocument();
    expect(save.disabled).toBe(true);
    expect(screen.queryByTestId('haru-dirty-dot')).toBeNull();

    act(() => { typeInEditor(); });
    expect((screen.getByTestId('haru-save') as HTMLButtonElement).disabled).toBe(false);
    // The dot is a control too, not a decoration: it saves the bound file.
    const dot = screen.getByTestId('haru-dirty-dot');
    expect(dot.getAttribute('aria-label')).toMatch(/Unsaved changes/);
    await act(async () => {
      fireEvent.click(dot);
      await Promise.resolve();
    });
    expect(invoke).toHaveBeenCalledWith('fs_write_file', expect.objectContaining({ path: PATH }));
  });

  it('re-arms the affordance for the incoming file on every swap', () => {
    const view = renderEditor();
    act(() => { typeInEditor(); });
    expect(screen.getByTestId('haru-dirty-dot')).toBeInTheDocument();

    // B is clean, and the affordance must be B's: the flag is per FILE, read
    // from the path-keyed record, not from a boolean that survived the swap.
    renderEditorFor(view, PATH_B, 'other.ts', TEXT_B);
    expect(screen.queryByTestId('haru-dirty-dot')).toBeNull();
    expect((screen.getByTestId('haru-save') as HTMLButtonElement).disabled).toBe(true);

    // …and back to A, still dirty, still saveable.
    renderEditorFor(view, PATH, 'thing.ts', TEXT_A);
    expect(screen.getByTestId('haru-dirty-dot')).toBeInTheDocument();
    expect((screen.getByTestId('haru-save') as HTMLButtonElement).disabled).toBe(false);
  });
});
