/**
 * An already-open tab must show its text the moment you come back to it.
 *
 * Reported symptom: open a file, switch to another tab, come back - nothing is
 * there, and only a second click (or a re-open) makes the text appear.
 *
 * @monaco-editor/react keeps a model REGISTRY keyed by `path`, seeds a model
 * EXACTLY ONCE (when the model for the URI is created — `defaultValue` is
 * ignored from then on), swaps the live editor onto another URI when `path`
 * changes, and disposes the ATTACHED model when the component unmounts. A pane
 * renders ONE editor and changes its `path`, so every tab's text lives in a
 * registry model rather than in a second, hidden editor. Four separate
 * properties have to hold, and the tests below pin each one:
 *
 *  1. THE PANE SWAPS THE MODEL INSTEAD OF MOUNTING A SECOND EDITOR. A hidden
 *     tab is a thing that may not exist at all: an editor created inside a
 *     `display: none` pane is created in a 0x0 host and inherits degenerate
 *     monaco font metrics that `layout()` cannot repair.
 *  2. THE INACTIVE TAB'S BUFFER SURVIVES THE SWAP. The registry still holds it,
 *     the swap does not dispose it, and returning re-attaches the same
 *     instance - never a re-seeded copy.
 *  3. THE `content` PROP IS NEVER EMPTY for a tab that has text. The model is
 *     created from whatever `content` the store held at that moment, so a
 *     momentary gap in the store (a legacy content-less persisted entry, a
 *     restore that has not landed, a re-open mid-flight) would otherwise bake
 *     an empty model in.
 *  4. HYDRATION OUTLASTS THE MODEL'S ARRIVAL. The real library creates the
 *     model only after `loader.init()` resolves, i.e. AFTER the parent's
 *     effects have run. A hydration pass that gave up on the first `getModel()
 *     === null` would leave the tab blank forever.
 *
 * The monaco double models that async gap explicitly - the editor's creation is
 * queued and only `resolveLoader()` runs it, which is strictly after every
 * parent effect - and records every `defaultValue` the library was handed, so
 * each test fails if the corresponding guarantee is removed.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, act, cleanup } from '@testing-library/react';
import { createStore } from 'zustand/vanilla';

type Tab = { path: string; name: string; kind: string; content?: string };
type Pane = { id: string; tabs: string[]; active: string | null };
type State = {
  slidePanelTabs: Tab[];
  slidePanelActiveTab: string | null;
  slidePanelOpen: boolean;
  slidePanes: Pane[];
  focusedPaneId: string;
  dirtyFiles: string[];
  terminalVisible: boolean;
  rightPanelOpen: boolean;
  leftSidebarCollapsed: boolean;
  currentDir: string;
  setFileDirty: ReturnType<typeof vi.fn>;
  addNotification: ReturnType<typeof vi.fn>;
  setSlidePanelTabContent: ReturnType<typeof vi.fn>;
};
type EditorProps = {
  path: string;
  defaultValue?: string;
  language?: string;
  saveViewState?: boolean;
  options: Record<string, unknown>;
  onMount: (editor: unknown, monaco: unknown) => void;
  onChange?: (value: string) => void;
};

const h = vi.hoisted(() => {
  const events: string[] = [];
  const seeded = new Map<string, string>();
  const latest = new Map<string, string>();
  const pending: (() => void)[] = [];
  const viewStates = new Map<string, unknown>();
  const models = new Map<string, ReturnType<typeof makeModel>>();
  /** The order in which the stand-in was bound to a path: the mount, then every
   *  `path` change. No repeats, so it doubles as the mount log. */
  const editorPaths: string[] = [];

  const makeModel = (uri: string) => ({
    _value: '',
    _disposed: false,
    uri: { toString: () => uri, path: uri.replace(/^file:\/\//, '/') },
    getValue() { return this._value; },
    setValue(v: string) { events.push(`set:${uri}:${v}`); this._value = v; },
    getLineCount() { return this._value ? this._value.split('\n').length : 1; },
    getMaxColumn: () => 200,
    getLineMaxColumn: () => 200,
    getVersionId: () => 1,
    isDisposed() { return this._disposed; },
    getLanguageId: () => 'typescript',
    getFullModelRange: () => ({ startLineNumber: 1, startColumn: 1, endLineNumber: 999, endColumn: 1 }),
    getValueInRange() { return this._value; },
    getOffsetAt: () => 0,
    getPositionAt: () => ({ lineNumber: 1, column: 1 }),
    getWordUntilPosition: () => ({ word: 'x', startColumn: 1, endColumn: 2 }),
    onDidChangeContent: () => ({ dispose: () => {} }),
    pushEditOperations(_s: unknown, ops: { text: string }[]) { if (ops[0]) this._value = ops[0].text; return null; },
    pushStackElement() {},
    popStackElement() {},
    dispose() { this._disposed = true; events.push(`dispose:${uri}`); models.delete(uri); },
  });

  /** An editor double with a REAL attached model, because the swap is the thing
   *  under test: `setModel` rebinds it and fires onDidChangeModel, exactly as
   *  monaco does. */
  const makeEditor = (model: ReturnType<typeof makeModel>) => {
    let current: ReturnType<typeof makeModel> | null = model;
    let position = { lineNumber: 1, column: 1 };
    const modelListeners: ((e: { oldModel: unknown; newModel: unknown }) => void)[] = [];
    const changeListeners: (() => void)[] = [];
    return {
      changeListeners,
      updateOptions: (_options: Record<string, unknown>) => {},
      getModel: () => current,
      setModel: (next: ReturnType<typeof makeModel>) => {
        const oldModel = current;
        current = next;
        for (const cb of modelListeners) cb({ oldModel, newModel: next });
      },
      onDidChangeModel: (cb: (e: { oldModel: unknown; newModel: unknown }) => void) => {
        modelListeners.push(cb);
        return { dispose: () => {} };
      },
      getValue: () => current?.getValue() ?? '',
      getSelection: () => null,
      getSelections: () => [],
      setSelection: () => {},
      getPosition: () => position,
      setPosition: (p: { lineNumber: number; column: number }) => { position = p; },
      revealLineInCenter: () => {},
      revealPositionInCenter: () => {},
      getScrolledVisiblePosition: () => ({ top: 20, left: 20 }),
      getDomNode: () => null,
      hasTextFocus: () => false,
      focus: () => {},
      layout: vi.fn(),
      getOption: () => undefined,
      getScrollTop: () => 0,
      saveViewState: () => ({ scrollTop: 0, cursorState: [{ position: { ...position } }] }),
      restoreViewState: (s: { cursorState?: { position?: { lineNumber: number; column: number } }[] } | null) => {
        const p = s?.cursorState?.[0]?.position;
        if (p) position = { lineNumber: p.lineNumber, column: p.column };
        return s ?? null;
      },
      executeEdits: () => true,
      createDecorationsCollection: () => ({ set: vi.fn(), clear: vi.fn(), dispose: vi.fn() }),
      onMouseDown: () => ({ dispose: () => {} }),
      onMouseMove: () => ({ dispose: () => {} }),
      onDidScrollChange: () => ({ dispose: () => {} }),
      onDidChangeCursorPosition: () => ({ dispose: () => {} }),
      onDidChangeModelContent: (cb: () => void) => {
        changeListeners.push(cb);
        return { dispose: () => {} };
      },
      onContextMenu: () => ({ dispose: () => {} }),
      addCommand: (k: number, fn: () => void) => { void k; void fn; return 'id'; },
      getAction: () => undefined,
      deltaDecorations: () => ['d'],
      dispose: () => { current = null; },
    };
  };

  /** The registry's create half. The text is a CONSTRUCTOR ARGUMENT, which is
   *  what makes "a swap never re-seeded" a real assertion rather than a
   *  tautology: a model that has just been created is not the result of a write
   *  to an existing model. */
  const createModel = (value: string, uri: string) => {
    const model = makeModel(uri);
    seeded.set(uri, value);
    model.setValue(value);
    models.set(uri, model);
    return model;
  };

  const state: State = {
    slidePanelTabs: [] as Tab[],
    slidePanelActiveTab: null as string | null,
    slidePanelOpen: true,
    slidePanes: [] as { id: string; tabs: string[]; active: string | null }[],
    focusedPaneId: 'main',
    dirtyFiles: [] as string[],
    terminalVisible: true,
    rightPanelOpen: true,
    leftSidebarCollapsed: false,
    currentDir: 'C:/p',
    setFileDirty: vi.fn(),
    addNotification: vi.fn(),
    setSlidePanelTabContent: vi.fn(),
  };

  // -- The path-keyed slice, as a second store ------------------------------
  // The dirty affordance, breadcrumbs, blame HUD and view state are per-FILE
  // now, and a model swap keeps the surface mounted, so they cannot live in
  // component state. `DEFAULT_EDITOR_TAB` has to be a frozen, STABLE object for
  // the same reason it is one in production: `s.editorTabs[path] ??
  // DEFAULT_EDITOR_TAB` runs on every render, and a fresh `{}` per call would
  // re-render forever.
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
  type EditorTabRecord = Record<string, unknown>;
  let editorTabs: Record<string, EditorTabRecord> = {};
  const tabListeners = new Set<() => void>();
  const methods = {
    patchEditorTab(path: string, patch: EditorTabRecord) {
      const prev = editorTabs[path] ?? (DEFAULT_EDITOR_TAB as unknown as EditorTabRecord);
      editorTabs = { ...editorTabs, [path]: { ...prev, ...patch } };
      notify();
    },
    dropEditorTab(path: string) {
      if (!(path in editorTabs)) return;
      const next = { ...editorTabs };
      delete next[path];
      editorTabs = next;
      notify();
    },
    retainEditorTabs(keep: ReadonlySet<string>) {
      const stale = Object.keys(editorTabs).filter((p) => !keep.has(p));
      if (stale.length === 0) return;
      const next = { ...editorTabs };
      for (const p of stale) delete next[p];
      editorTabs = next;
      notify();
    },
    subscribe(l: () => void) {
      tabListeners.add(l);
      return () => { tabListeners.delete(l); };
    },
  };
  // `getSnapshot` has to be identity-STABLE between changes or
  // useSyncExternalStore re-renders forever, so the snapshot object is rebuilt
  // on notify rather than derived on every read.
  type TabSnapshot = typeof methods & { editorTabs: Record<string, EditorTabRecord> };
  let tabSnapshot: TabSnapshot = { ...methods, editorTabs };
  function notify() {
    tabSnapshot = { ...methods, editorTabs };
    for (const l of [...tabListeners]) l();
  }
  const editorTabApi = {
    getState: () => tabSnapshot,
    subscribe: methods.subscribe,
    reset() {
      editorTabs = {};
      notify();
    },
  };

  return {
    models, events, seeded, latest, pending, viewStates,
    editors: [] as ReturnType<typeof makeEditor>[],
    editorPaths,
    makeModel, makeEditor, createModel, state,
    DEFAULT_EDITOR_TAB, editorTabApi,
    currentProject: null as { path: string } | null,
  };
});

const store = createStore<State>(() => h.state);

// -- The path-keyed slice, as its own store ---------------------------------
// The dirty affordance, breadcrumbs, blame HUD and view state are per-FILE now,
// and a model swap keeps the surface mounted, so they cannot live in component
// state. It has to be doubled here rather than left to the real store, because
// this file mocks `../../store` wholesale for `useStore` — and a mock that omits
// an export fails at the first `useEditorTabStore.getState()` with "No
// 'useEditorTabStore' export is defined on the mock", which reads like a product
// failure and is not one.
//
// The slice itself lives in the hoisted harness above: a `vi.mock` factory runs
// BEFORE this module body, so anything the factory RETURNS has to come out of
// `vi.hoisted`. Only the hook wiring - which runs at render time, long after the
// body - is built in the factory.
vi.mock('../../store', async () => {
  const { useSyncExternalStore } = await import('react');
  const api = h.editorTabApi;
  const useEditorTabStore = Object.assign(
    (selector?: (s: { editorTabs: Record<string, Record<string, unknown>> }) => unknown) => {
      const s = useSyncExternalStore(
        (l: () => void) => api.subscribe(l),
        () => api.getState(),
        () => api.getState(),
      );
      return selector ? selector(s) : s;
    },
    {
      getState: () => api.getState(),
      subscribe: (l: () => void) => api.subscribe(l),
    },
  );

  /** `useStore` over the double - a real subscription, so `memo` re-renders. */
  const useStore = Object.assign(
    (selector?: (s: State) => unknown) => {
      const s = useSyncExternalStore(store.subscribe, () => store.getState(), () => store.getState());
      return selector ? selector(s) : s;
    },
    {
      getState: () => store.getState(),
      subscribe: (l: (s: State, p: State) => void) => store.subscribe(l),
      setState: (p: Partial<State>) => store.setState(p),
    },
  );

  return { useStore, useEditorTabStore, DEFAULT_EDITOR_TAB: h.DEFAULT_EDITOR_TAB };
});

vi.mock('monaco-editor', () => {
  class Emitter {
    listeners: ((e: unknown) => void)[] = [];
    event = (cb: (e: unknown) => void) => { this.listeners.push(cb); return { dispose: () => {} }; }
    fire(e: unknown) { for (const cb of this.listeners) cb(e); }
    dispose() {}
  }
  return {
    editor: {
      create: () => h.makeEditor(h.makeModel('file:///unused')),
      defineTheme: vi.fn(),
      setTheme: vi.fn(),
      getModel: (uri: { toString(): string }) => h.models.get(uri.toString()) ?? null,
      // The registry's create half - see `h.createModel`.
      createModel: (value: string, _language: string, uri: { toString(): string }) =>
        h.createModel(value, uri.toString()),
      getModels: () => [...h.models.values()],
      getEditors: () => [],
      setModelMarkers: vi.fn(),
      remeasureFonts: vi.fn(),
      onDidCreateModel: () => ({ dispose: () => {} }),
      onDidCreateEditor: () => ({ dispose: () => {} }),
      createDecorationsCollection: () => ({ set: vi.fn(), clear: vi.fn(), dispose: vi.fn() }),
      OverviewRulerLane: { Right: 1 },
      MouseTargetType: { GUTTER_GLYPH_MARGIN: 2, GUTTER_LINE_NUMBERS: 3, GUTTER_LINE_DECORATIONS: 4, CONTENT_TEXT: 6 },
      TrackedRangeStickiness: { NeverGrowsWhenTypingAtEdges: 1 },
      EditorOption: { readOnly: 1 },
    },
    Uri: { parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\//, '/') }) },
    Range: class { constructor(public a = 1, public b = 1, public c = 1, public d = 1) {} },
    KeyMod: { CtrlCmd: 2048, Shift: 1024, Alt: 512 },
    KeyCode: { KeyS: 49, KeyD: 34, KeyL: 42, KeyI: 39, KeyZ: 56, Equal: 86, Minus: 88, Digit0: 21, NumpadAdd: 109, NumpadSubtract: 111 },
    MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
    Emitter,
    languages: {
      getLanguages: () => [{ id: 'typescript' }, { id: 'plaintext' }],
      // The full registration surface. A missing one is not a lint error, it is
      // a `TypeError` thrown out of the first mount - and only the FIRST, since
      // the registration is memoised per module load, so it fails exactly one
      // test and passes the rest.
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

// The real library's model lifecycle, reproduced because the swap is the thing
// every test here turns on: ONE model per `path` in a registry that only ever
// SEEDS at creation; the model is created only after `loader.init()` resolves;
// a `path` change re-attaches the live editor to the other model with
// `saveViewState` / `restoreViewState` around the call; and unmount disposes
// the ATTACHED model - which is why a tab switch must not unmount this.
vi.mock('@monaco-editor/react', async () => {
  const React = await import('react');
  type Model = ReturnType<typeof h.makeModel>;
  type Editor = ReturnType<typeof h.makeEditor>;

  /** The library's `getOrCreateModel`, verbatim: an existing model for the URI
   *  is returned AS IS, so the seeding text is only ever used at creation. */
  function getOrCreateModel(value: string, path: string): Model {
    return h.models.get(path) ?? h.createModel(value, path);
  }

  return {
    loader: { config: vi.fn() },
    default: function StandInEditor(props: EditorProps) {
      const ref = React.useRef<HTMLDivElement | null>(null);
      const editorRef = React.useRef<Editor | null>(null);
      const [ready, setReady] = React.useState(false);
      // The path the editor is currently bound to - the library's
      // `usePrevious(path)`, which resolves to exactly this.
      const boundPath = React.useRef(props.path);
      // `latest` deliberately captures the newest props: every effect below
      // reads the then-current `defaultValue` and `path`.
      const latest = React.useRef(props);
      latest.current = props;
      h.latest.set(props.path, props.defaultValue ?? '');

      // The order in which this stand-in was bound to a path: the mount, then
      // every `path` change, with no repeats. A second entry for a path already
      // in the list is a second editor, never a re-render.
      React.useEffect(() => {
        h.editorPaths.push(props.path);
      }, [props.path]);

      // createEditor - once the loader resolves. In the real library that is
      // strictly after every parent effect has already run.
      React.useEffect(() => {
        let dispose: (() => void) | undefined;
        h.pending.push(() => {
          const p = latest.current;
          const model = getOrCreateModel(p.defaultValue ?? '', p.path);
          const editor = h.makeEditor(model);
          editorRef.current = editor;
          h.editors.push(editor);
          p.onMount(editor, { getModel: () => model });
          if (p.saveViewState) {
            editor.restoreViewState(h.viewStates.get(p.path) as never);
          }
          setReady(true);
          dispose = () => {
            // disposeEditor: the ATTACHED model, then the editor. The other
            // paths' models are untouched, which is what keeps an inactive
            // tab's buffer in the registry.
            (editorRef.current?.getModel() as Model | null)?.dispose();
            editorRef.current?.dispose();
            editorRef.current = null;
          };
        });
        return () => {
          h.pending.length = 0;
          dispose?.();
          dispose = undefined;
        };
      }, []);

      // The swap. Keyed on `path` only, exactly like the library's useUpdate.
      React.useEffect(() => {
        if (!ready) return;
        const editor = editorRef.current;
        if (!editor) return;
        const p = latest.current;
        const model = getOrCreateModel(p.defaultValue ?? '', p.path);
        if (model !== editor.getModel()) {
          if (p.saveViewState) h.viewStates.set(boundPath.current, editor.saveViewState());
          editor.setModel(model);
          if (p.saveViewState) editor.restoreViewState(h.viewStates.get(p.path) as never);
        }
        boundPath.current = p.path;
      }, [props.path, ready]);

      React.useEffect(() => {
        editorRef.current?.updateOptions(latest.current.options);
      }, [props.options]);

      return React.createElement('div', { ref, 'data-testid': `monaco-host:${latest.current.path}` });
    },
  };
});

vi.mock('../../lib/editor/workers/editor.worker?worker&url', () => ({ default: 'e' }));
vi.mock('../../lib/editor/workers/ts.worker?worker&url', () => ({ default: 't' }));
vi.mock('../../lib/editor/workers/json.worker?worker&url', () => ({ default: 'j' }));
vi.mock('../../lib/editor/workers/css.worker?worker&url', () => ({ default: 'c' }));
vi.mock('../../lib/editor/workers/html.worker?worker&url', () => ({ default: 'm' }));
vi.mock('../../lib/editor/languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../../lib/editor/languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));
vi.mock('../../store/haruStore', () => ({ useHaruStore: (s: (x: unknown) => unknown) => s({ currentProject: h.currentProject }) }));
vi.mock('../../lib/lsp/lspClient', () => ({
  getLspClient: () => ({
    didOpen: vi.fn(), didChange: vi.fn(), didClose: vi.fn(),
    isRunning: () => false, startServer: vi.fn().mockResolvedValue('s'),
    formatDocument: vi.fn(), getDocumentSymbolsTyped: vi.fn().mockResolvedValue([]),
  }),
}));
// The double honours the selector, because that is the hook's contract: a
// zustand selector hook is CALLED with the state, and the previous double
// ignored the selector and returned the whole store, which only happened to
// work while the viewer passed a selector that did the work itself. The editor
// status selector (`hooks/useEditorStatus`) reads `serverStatuses` through a
// plain selector, so a double that drops it hands the hook an object where a
// Map belongs.
vi.mock('../../lib/lsp/lspStore', () => {
  const s = { diagnostics: new Map(), getDiagnostics: () => [], serverStatuses: new Map() };
  const useLspStore = Object.assign(
    (selector?: (x: typeof s) => unknown) => (selector ? selector(s) : s),
    { getState: () => s, subscribe: () => () => {} },
  );
  return { useLspStore };
});
vi.mock('../../lib/api/git', () => ({ gitBlame: vi.fn().mockResolvedValue([]) }));
vi.mock('../../lib/api/files', () => ({ sandboxRoot: () => 'C:/p' }));
vi.mock('../../store/debugStore', () => ({
  useDebugStore: Object.assign(
    () => ({ breakpoints: {} }),
    { getState: () => ({ breakpoints: {}, toggleBreakpoint: vi.fn() }), subscribe: () => () => {} },
  ),
}));

class RO { observe() {} unobserve() {} disconnect() {} }
(globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;

import SlidePanelViewer, { _resetLastKnownTabContent } from '../SlidePanelViewer';

const A = 'C:/p/src/a.ts';
const B = 'C:/p/src/b.ts';
const URI_A = 'file:///C:/p/src/a.ts';
const URI_B = 'file:///C:/p/src/b.ts';
const TEXT_A = 'export const a = 1;';
const TEXT_B = 'export const b = 2;';

function setTabs(tabs: Tab[], active: string) {
  store.setState({
    slidePanelTabs: tabs,
    slidePanelActiveTab: active,
    slidePanes: [{ id: 'main', tabs: tabs.map((t) => t.path), active }],
    focusedPaneId: 'main',
  });
}

/** The loader resolving: the models finally exist. */
function resolveLoader() {
  act(() => {
    const queued = h.pending.splice(0, h.pending.length);
    for (const run of queued) run();
  });
}

/** Activate a tab the way TabBar does, and re-render. */
function clickTab(path: string) {
  act(() => {
    const paths = store.getState().slidePanelTabs.map((t) => t.path);
    store.setState({
      slidePanelActiveTab: path,
      slidePanes: [{ id: 'main', tabs: paths, active: path }],
      focusedPaneId: 'main',
    });
  });
}

function modelValue(path: string): string | undefined {
  return h.models.get(`file:///${path}`)?.getValue();
}

/** One file's record in the path-keyed slice. */
function editorTabRecord(path: string): Record<string, unknown> | undefined {
  return h.editorTabApi.getState().editorTabs[path];
}

/** The one live editor - there is exactly one per pane. */
function liveEditor(): ReturnType<typeof h.makeEditor> {
  const editor = h.editors[h.editors.length - 1];
  if (!editor) throw new Error('no editor was created');
  return editor;
}

/** A REAL keystroke in the file that is on screen: moves the buffer and then
 *  fires the same events monaco would, so the surface's dirty edge and its
 *  per-file "the buffer has moved" latch are both armed the way a real edit
 *  arms them. Writing the model directly would leave both unarmed and make a
 *  "never re-seeded" assertion pass for the wrong reason. */
function typeIn(path: string, text: string) {
  const model = h.models.get(`file:///${path}`);
  if (!model) throw new Error(`no model for ${path}`);
  const editor = liveEditor();
  if (editor.getModel() !== model) throw new Error(`${path} is not the file on screen`);
  model.setValue(text);
  act(() => {
    for (const cb of editor.changeListeners) cb();
  });
}

/** The single monaco host in the pane. Its `data-testid` follows the bound path,
 *  but it is always the SAME DOM node - a second editor would be a second node. */
function monacoHost(): HTMLElement {
  const host = document.querySelector<HTMLElement>('[data-testid^="monaco-host:"]');
  if (!host) throw new Error('no monaco host is mounted');
  return host;
}

function allMonacoHosts(): HTMLElement[] {
  return Array.from(document.querySelectorAll<HTMLElement>('[data-testid^="monaco-host:"]'));
}

/** The editor slot that holds the host. There is one per pane, not per tab. */
function editorSlot(): HTMLElement {
  const slot = monacoHost().closest('.haru-editor-tab') as HTMLElement | null;
  if (!slot) throw new Error('the monaco host is not inside an editor slot');
  return slot;
}

/** The slot bound to one path, or null when that path is not the one on screen. */
function slotFor(path: string): HTMLElement | null {
  const host = document.querySelector(`[data-testid="monaco-host:file:///${path}"]`);
  return (host?.closest('.haru-editor-tab') as HTMLElement | null) ?? null;
}

/** Mount, then let the loader resolve so the models exist. */
function mountResolved() {
  const out = render(<SlidePanelViewer />);
  resolveLoader();
  return out;
}

beforeEach(() => {
  h.events.length = 0;
  h.models.clear();
  h.seeded.clear();
  h.latest.clear();
  h.pending.length = 0;
  h.viewStates.clear();
  h.editors.length = 0;
  h.editorPaths.length = 0;
  h.currentProject = null;
  _resetLastKnownTabContent();
  h.editorTabApi.reset();
  localStorage.clear();
  // The double's state object is shared and mutated in place, so a test that
  // writes `dirtyFiles` has to hand it back.
  h.state.dirtyFiles = [];
  h.state.setFileDirty.mockClear();
  h.state.addNotification.mockClear();
  h.state.setSlidePanelTabContent.mockClear();
  setTabs([
    { path: A, name: 'a.ts', kind: 'text', content: TEXT_A },
    { path: B, name: 'b.ts', kind: 'text', content: TEXT_B },
  ], A);
});

afterEach(() => {
  cleanup();
});

describe('switching away and back', () => {
  it('shows the content on return, with no second click and nothing re-fetched', () => {
    mountResolved();
    expect(modelValue(A)).toBe(TEXT_A);

    clickTab(B);
    expect(modelValue(B)).toBe(TEXT_B);
    // The one slot in the pane now names B; there is no slot left over for A.
    expect(slotFor(B)).not.toBeNull();
    expect(slotFor(A)).toBeNull();

    clickTab(A);

    // The one assertion the bug report is about: the text is there the instant
    // the tab is active again.
    expect(slotFor(A)).not.toBeNull();
    expect(editorSlot().style.display).toBe('flex');
    expect(modelValue(A)).toBe(TEXT_A);
    // Nothing was re-seeded or re-read to make that happen: exactly two `set`
    // events in the whole test, both of them a model's CREATION.
    expect(h.events.filter((e) => e.startsWith('set:'))).toEqual([
      `set:${URI_A}:${TEXT_A}`,
      `set:${URI_B}:${TEXT_B}`,
    ]);
  });

  it('keeps the very same model instance across the switch', () => {
    mountResolved();
    const before = h.models.get(URI_A);

    clickTab(B);
    clickTab(A);

    // A re-created model would be seeded from `defaultValue` once and for all;
    // the identity check is what proves the switch left it alone.
    expect(h.models.get(URI_A)).toBe(before);
    expect(h.events).not.toContain(`dispose:${URI_A}`);
  });

  it('holds every text tab in the registry, not in a second hidden editor', () => {
    const { container } = mountResolved();
    // ONE editor for the pane. A hidden tab is a thing that may not exist: an
    // editor created inside a `display: none` pane is created in a 0x0 host and
    // inherits degenerate monaco font metrics that layout() cannot repair.
    const hostOnA = monacoHost();
    expect(allMonacoHosts()).toHaveLength(1);
    expect(container.querySelectorAll('.haru-editor-tab')).toHaveLength(1);

    clickTab(B);
    expect(allMonacoHosts()).toHaveLength(1);
    // …and it is the SAME DOM node, re-pointed at the other tab.
    expect(monacoHost()).toBe(hostOnA);
    expect(container.querySelectorAll('.haru-editor-tab')).toHaveLength(1);

    // BOTH buffers are in the registry, so neither tab can lose its text.
    expect(modelValue(A)).toBe(TEXT_A);
    expect(modelValue(B)).toBe(TEXT_B);
  });

  it('saves and restores view state around the swap, keyed by the outgoing path', () => {
    mountResolved();
    // B has never been on screen, so the registry seeds it on the swap…
    clickTab(B);
    expect(modelValue(B)).toBe(TEXT_B);
    // …and the outgoing path's state is saved, not the incoming one's.
    expect(h.viewStates.has(URI_A)).toBe(true);
    expect(h.viewStates.has(URI_B)).toBe(false);

    clickTab(A);
    // Now B is outgoing, and A's own state comes back.
    expect(h.viewStates.has(URI_B)).toBe(true);
    expect(h.editorPaths).toEqual([URI_A, URI_B, URI_A]);
    expect(h.editors).toHaveLength(1);
  });
});

describe('the content prop is never empty for a tab that has text', () => {
  it('holds the text when the store copy momentarily disappears', () => {
    mountResolved();
    expect(h.latest.get(URI_A)).toBe(TEXT_A);

    // The gap: a legacy content-less persisted entry, a restore that has not
    // landed yet, or a re-open whose read_file is still in flight.
    act(() => {
      store.setState({
        slidePanelTabs: [
          { path: A, name: 'a.ts', kind: 'text' },
          { path: B, name: 'b.ts', kind: 'text', content: TEXT_B },
        ],
      });
    });

    // The library ignores `defaultValue` after the first render, so a prop that
    // drops to '' here is the moment a tab becomes unrecoverable.
    expect(h.latest.get(URI_A)).toBe(TEXT_A);
    expect(modelValue(A)).toBe(TEXT_A);
  });

  it('seeds a freshly created model with the text after a close + re-open', () => {
    mountResolved();
    expect(h.seeded.get(URI_A)).toBe(TEXT_A);
    cleanup();

    // Re-opened before the store's copy is back: the tab entry has no content.
    setTabs([{ path: A, name: 'a.ts', kind: 'text' }], A);
    mountResolved();

    expect(h.seeded.get(URI_A)).toBe(TEXT_A);
    expect(modelValue(A)).toBe(TEXT_A);
  });
});

describe('hydration outlasts the arrival of the model', () => {
  it('fills a model that only shows up after the content did', async () => {
    // A tab restored from storage: no content at mount, and the model does not
    // exist yet either. Content lands first, the loader resolves second - the
    // exact order the one-shot hydration used to lose.
    setTabs([{ path: A, name: 'a.ts', kind: 'text' }, { path: B, name: 'b.ts', kind: 'text' }], A);
    render(<SlidePanelViewer />);
    expect(h.models.has(URI_A)).toBe(false);

    act(() => {
      store.setState({
        slidePanelTabs: [
          { path: A, name: 'a.ts', kind: 'text', content: TEXT_A },
          { path: B, name: 'b.ts', kind: 'text' },
        ],
      });
    });
    resolveLoader();
    // The retry ladder, not a single pass.
    await act(async () => { await new Promise((r) => setTimeout(r, 120)); });

    expect(modelValue(A)).toBe(TEXT_A);
  });

  it('never hydrates over a buffer the user has edited', async () => {
    mountResolved();
    const model = h.models.get(URI_A)!;
    model.setValue('user typed this');
    act(() => {
      store.setState({
        dirtyFiles: [A],
        slidePanelTabs: [
          { path: A, name: 'a.ts', kind: 'text', content: '' },
          { path: B, name: 'b.ts', kind: 'text', content: TEXT_B },
        ],
      });
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 120)); });
    expect(model.getValue()).toBe('user typed this');
  });

  it('a swap back into a tab with unsaved edits re-attaches, never re-seeds', async () => {
    // The swap-time case the per-file latch exists for: the store's copy of A is
    // still the ORIGINAL text (the hot-exit debounce has not run), so a seeding
    // pass has something plausible to write over the top of the user's work.
    mountResolved();
    typeIn(A, 'user typed this');
    // The keystroke armed both guards: the file is dirty, and the surface has
    // recorded that this path's buffer has moved.
    expect(h.state.setFileDirty).toHaveBeenCalledWith(A, true);
    expect(editorTabRecord(A)?.dirty).toBe(true);
    const afterTyping = [...h.events];

    clickTab(B);
    clickTab(A);
    await act(async () => { await new Promise((r) => setTimeout(r, 120)); });

    expect(modelValue(A)).toBe('user typed this');
    // The ONLY thing that happened after the keystroke is B's model being
    // created, from B's own `defaultValue`. A's model was never written, so
    // nothing re-seeded the buffer that holds the user's work.
    expect(h.events.slice(afterTyping.length)).toEqual([`set:${URI_B}:${TEXT_B}`]);
    // …and it is the same model, re-attached, not a fresh one.
    expect(liveEditor().getModel()).toBe(h.models.get(URI_A));
  });
});

describe('a pane that lost its active tab', () => {
  it('still shows a tab instead of rendering nothing until the next click', () => {
    mountResolved();
    // reconcilePanes nulls `active` whenever it is not among the pane's tabs;
    // the pane then has to fall back to the store's global active.
    act(() => {
      store.setState({
        slidePanes: [{ id: 'main', tabs: [A, B], active: null }],
        slidePanelActiveTab: A,
      });
    });

    expect(slotFor(A)).not.toBeNull();
    expect(editorSlot().style.display).toBe('flex');
    expect(modelValue(A)).toBe(TEXT_A);
  });
});

describe('how a file is named in the chrome', () => {
  // The tab label is project-relative - an absolute path burns the tab's whole
  // width and is not a VS Code idiom - and the full path lives in its `title`.
  // It used to appear TWICE: once in the tab and once in a status strip under
  // the editor. There is one status bar now (the app footer), so the tab is the
  // only node in here that names the file, and it is the one that carries the
  // absolute-path tooltip.
  const labelledWith = (container: HTMLElement, path: string) =>
    [...container.querySelectorAll(`[title="${path}"]`)];

  it('shows the project-relative path once, in the tab, with the absolute path as its title', () => {
    h.currentProject = { path: 'C:/p' };
    const { container } = mountResolved();

    const nodes = labelledWith(container, A);
    expect(nodes.length).toBe(1); // the tab - the status strip is gone
    for (const node of nodes) {
      expect(node.textContent).toContain('src/a.ts');
      expect(node.textContent).not.toContain('C:/p');
    }
  });

  it('falls back to the bare file name when there is no project root', () => {
    h.currentProject = null;
    const { container } = mountResolved();

    const nodes = labelledWith(container, A);
    expect(nodes.length).toBe(1);
    for (const node of nodes) {
      expect(node.textContent).toContain('a.ts');
      expect(node.textContent).not.toContain('C:/p');
    }
  });

  it('renders no status strip under the editor any more', () => {
    h.currentProject = { path: 'C:/p' };
    const { container } = mountResolved();

    // Each of these belonged to the deleted strip and nowhere else: the caret
    // readout, the mode hints, and the always-drawn `LSP ?`/`LSP ?` chip. The
    // footer renders them now, from the same `useEditorStatus` selector.
    expect(container.textContent).not.toMatch(/\bLn \d+, Col \d+/);
    expect(container.querySelector('.haru-kbd')).toBeNull();
    expect(container.textContent).not.toContain('LSP');
    // …and nothing else in the panel names the file either.
    expect(labelledWith(container, A).length).toBe(1);
  });
});
