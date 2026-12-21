/**
 * Regression guard for the editor host chain's width contract.
 *
 * A screenshot showed the tab strip and the status strip filling the pane while
 * the Monaco canvas stopped ~640px in (minimap parked at that edge instead of
 * the pane's right edge). A node in that chain was resolving to a
 * *content-measured* width instead of the pane's, so this test walks the
 * rendered chain and fails on any level that declares a fixed width, a fixed
 * max-width, a non-proportional flex basis, or nothing at all - the last case
 * being a level that would silently size itself from its content.
 *
 * One level of the chain lives in the read-only Monaco surface
 * (`components/editor/MonacoEditor.tsx`), so it is pinned from the stylesheet by
 * `.haru-editor-tab > *` instead of inline. `effectiveDecls` merges the two
 * sources the way the cascade does, so the guard covers inline- and
 * stylesheet-owned levels alike.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render } from '@testing-library/react';
import workspaceCss from '../../styles/workspace.css?raw';
import monacoSrc from '../editor/MonacoEditor.tsx?raw';
import viewerSrc from '../SlidePanelViewer.tsx?raw';

// react-resizable-panels observes its group; jsdom has no ResizeObserver.
class RO {
  observe() {}
  unobserve() {}
  disconnect() {}
}
(globalThis as unknown as { ResizeObserver: unknown }).ResizeObserver = RO;

// Keep the import graph light: every module below drags in monaco / tauri /
// xterm, and none of them take part in the width contract under test.
const h = vi.hoisted(() => {
  const state = {
    slidePanelTabs: [] as unknown[],
    slidePanelActiveTab: null as string | null,
    slidePanes: [] as unknown[],
    focusedPaneId: 'main' as string | null,
    dirtyFiles: [] as string[],
    closeSlidePanelTab: () => {},
    setActiveInPane: () => {},
    moveTabBetweenPanes: () => {},
    setFocusedPane: () => {},
  };
  const useStore = ((selector?: (s: typeof state) => unknown) =>
    selector ? selector(state) : state) as unknown as {
    (selector?: (s: typeof state) => unknown): unknown;
    getState: () => typeof state;
    subscribe: () => () => void;
  };
  useStore.getState = () => state;
  useStore.subscribe = () => () => {};

  // The path-keyed slice, which the viewer prunes on every tab-list change. The
  // width contract does not read it, but the render path does - and a mock that
  // omits the export fails at the first `useEditorTabStore.getState()` with
  // "No 'useEditorTabStore' export is defined on the mock", which reads like a
  // product failure and is not one.
  const editorTabState = {
    editorTabs: {} as Record<string, unknown>,
    patchEditorTab: () => {},
    dropEditorTab: () => {},
    retainEditorTabs: () => {},
  };
  const useEditorTabStore = (() => editorTabState) as unknown as {
    (): typeof editorTabState;
    getState: () => typeof editorTabState;
    subscribe: () => () => void;
  };
  useEditorTabStore.getState = () => editorTabState;
  useEditorTabStore.subscribe = () => () => {};

  return { state, useStore, useEditorTabStore };
});

vi.mock('../../store', () => ({ useStore: h.useStore, useEditorTabStore: h.useEditorTabStore }));
vi.mock('../../store/haruStore', () => ({
  useHaruStore: (s: (state: { currentProject: null }) => unknown) => s({ currentProject: null }),
}));
vi.mock('../../lib/lsp/lspStore', () => ({
  useLspStore: (s: (state: { serverStatuses: Map<string, unknown> }) => unknown) =>
    s({ serverStatuses: new Map() }),
}));
vi.mock('../../lib/editor/monacoSetup', () => ({
  extForName: (name: string) => (name.split('.').pop() ?? '').toLowerCase(),
}));
vi.mock('../../lib/api/files', () => ({ sandboxRoot: () => '' }));
vi.mock('../../store/terminalStore', () => ({
  MAX_EDITOR_PANES: 4,
  reconcilePanes: (panes: unknown[]) => panes,
  splitEditorRight: () => null,
  closePane: () => {},
}));
vi.mock('../editor/EditorErrorBoundary', () => ({
  default: ({ children }: { children: unknown }) => children,
}));
vi.mock('../UnsavedWorkDialog', () => ({ UnsavedFileConfirm: () => null }));
// The stub mirrors the real surface exactly, because its shape is the thing
// under test: a flex-column root with `height: 100%` and no width of its own,
// holding the host div that <Editor> mounts into (MonacoEditor.tsx:864 and
// :940). The boundary renders no wrapper, so this root is the direct child of
// `.haru-editor-tab`.
vi.mock('../editor/MonacoEditor', () => ({
  default: ({ path }: { path: string }) => (
    <div data-monaco-root="" style={{ display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0 }}>
      <div
        data-testid={`editor-host:${path}`}
        style={{ flex: 1, minHeight: 0, minWidth: 0, width: '100%', position: 'relative' }}
      />
    </div>
  ),
  disposeMonacoForPath: () => {},
}));

import SlidePanelViewer from '../SlidePanelViewer';

const PANEL_ROOT = 'haru-editor-panel';
const TAB_SLOT = 'haru-editor-tab';
const MAIN_TAB = 'C:/p/src/app.ts';
const RIGHT_TAB = 'C:/p/src/util.ts';

function loadOneTab() {
  h.state.slidePanelTabs = [{ path: MAIN_TAB, name: 'app.ts', kind: 'text', content: 'x' }];
  h.state.slidePanelActiveTab = MAIN_TAB;
  h.state.slidePanes = [{ id: 'main', tabs: [MAIN_TAB], active: MAIN_TAB }];
  h.state.focusedPaneId = 'main';
}

function loadTwoPanes() {
  h.state.slidePanelTabs = [
    { path: MAIN_TAB, name: 'app.ts', kind: 'text', content: 'x' },
    { path: RIGHT_TAB, name: 'util.ts', kind: 'text', content: 'y' },
  ];
  h.state.slidePanelActiveTab = MAIN_TAB;
  h.state.slidePanes = [
    { id: 'main', tabs: [MAIN_TAB], active: MAIN_TAB },
    { id: 'right', tabs: [RIGHT_TAB], active: RIGHT_TAB },
  ];
  h.state.focusedPaneId = 'right';
}

/**
 * Ancestors of the editor host, outermost last, ending at `.haru-editor-panel`.
 * The host itself is excluded: it is inside the read-only Monaco surface and is
 * guarded from its own source below.
 */
function hostChain(host: HTMLElement): HTMLElement[] {
  const chain: HTMLElement[] = [];
  let node: HTMLElement | null = host.parentElement;
  while (node) {
    chain.push(node);
    if (node.classList.contains(PANEL_ROOT)) return chain;
    node = node.parentElement;
  }
  throw new Error(`editor host is not inside .${PANEL_ROOT}`);
}

/**
 * True for a length that pins the box regardless of the pane: a bare number
 * (which React emits as px) or an absolute unit. Percentages and `auto` are
 * relative to the parent, so they are not fixed widths.
 */
function isFixedLength(value: string | null | undefined): boolean {
  if (!value) return false;
  const v = value.trim();
  if (v === '' || v === 'auto' || v.endsWith('%')) return false;
  return /^-?\d*\.?\d+(px|r?em|vw|vh|ch|pt|cm|mm|in)?$/i.test(v);
}

/**
 * True for a flex basis that hands the pane its share: a percentage, or the
 * zero basis react-resizable-panels pairs with flex-grow. A non-zero px basis
 * would hand every split pane a fixed width.
 */
function isProportionalBasis(value: string | null | undefined): boolean {
  if (!value) return true;
  const v = value.trim();
  return v === '' || v === 'auto' || v === '0' || v === '0px' || v.endsWith('%');
}

/** CSS declarations of a rule body, as a lookup keyed by property name. */
function parseDecls(body: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of body.split(';')) {
    const i = part.indexOf(':');
    if (i > 0) out[part.slice(0, i).trim()] = part.slice(i + 1).trim();
  }
  return out;
}

function ruleBody(css: string, selector: RegExp): string | null {
  return css.match(selector)?.[1] ?? null;
}

/**
 * The declarations that govern a level, cascade-style: its stylesheet rule
 * first, then its own inline style on top. The two levels that are not styled
 * inline are the panel root (`.haru-editor-panel`) and the read-only Monaco
 * surface, pinned by `.haru-editor-tab > *`.
 */
function effectiveDecls(el: HTMLElement): Record<string, string> {
  const inline = parseDecls(
    Array.from(el.style)
      .map((prop) => `${prop}: ${el.style.getPropertyValue(prop)}`)
      .join(';')
  );
  let rule: Record<string, string> = {};
  if (el.classList.contains(PANEL_ROOT)) {
    const body = ruleBody(workspaceCss, /\.haru-editor-panel\s*\{([^}]*)\}/);
    if (body) rule = parseDecls(body);
  } else if (el.parentElement?.classList.contains(TAB_SLOT)) {
    const body = ruleBody(workspaceCss, /\.haru-editor-tab\s*>\s*\*\s*\{([^}]*)\}/);
    if (body) rule = parseDecls(body);
  }
  return { ...rule, ...inline };
}

function describeLevel(el: HTMLElement): string {
  if (el.hasAttribute('data-monaco-root')) return '<div monaco-root>';
  const id = el.getAttribute('data-testid') || el.className || el.tagName.toLowerCase();
  return `<${el.tagName.toLowerCase()} ${id}>`;
}

beforeEach(() => {
  loadOneTab();
});

describe('editor host chain - width contract', () => {
  it('reaches the panel root through fluid levels only', () => {
    const { getByTestId } = render(<SlidePanelViewer />);
    const chain = hostChain(getByTestId(`editor-host:${MAIN_TAB}`));

    // monaco root ? tab slot ? pane body ? pane root ? .haru-editor-panel
    expect(chain).toHaveLength(5);
    for (const level of chain) {
      const d = effectiveDecls(level);
      const where = describeLevel(level);
      // A level either inherits its width or takes 100% of the parent; a px
      // width is what strands the canvas with dead space to its right.
      expect(isFixedLength(d.width), `${where} width: ${d.width}`).toBe(false);
      // Still no cap, deliberately. A `max-width` here was tried and reverted:
      // centring the editor opened a ~260px void between the file tree and the
      // first line of code and stranded the minimap away from the window edge.
      // Readability at any width is `wordWrapColumn`'s job, not this box's.
      expect(isFixedLength(d['max-width']), `${where} max-width: ${d['max-width']}`).toBe(false);
      expect(isProportionalBasis(d['flex-basis']), `${where} flex-basis: ${d['flex-basis']}`).toBe(true);
      // Not a flex container ? the level would size itself from its content.
      expect(d.display, `${where} display`).toBe('flex');
    }
  });

  it('keeps min-width: 0 on every level so none of them can be squeezed', () => {
    const { getByTestId } = render(<SlidePanelViewer />);
    for (const level of hostChain(getByTestId(`editor-host:${MAIN_TAB}`))) {
      const d = effectiveDecls(level);
      const where = describeLevel(level);
      // A flex item without an explicit min-width resolves to its min-content
      // width - the longest unbreakable line of the open file. That is exactly
      // the ~640px canvas in the screenshot.
      expect(d['min-width'], where).toBeDefined();
      expect(['0', '0px'], `${where} min-width: ${d['min-width']}`).toContain(d['min-width']);
    }
  });

  it('pins the read-only Monaco surface from the tab slot, not from its own source', () => {
    const { getByTestId } = render(<SlidePanelViewer />);
    const monacoRoot = getByTestId(`editor-host:${MAIN_TAB}`).parentElement as HTMLElement;
    expect(monacoRoot.hasAttribute('data-monaco-root')).toBe(true);
    expect(monacoRoot.parentElement?.classList.contains(TAB_SLOT)).toBe(true);
    // The slot is the one level that reaches into a file this test cannot edit.
    expect(effectiveDecls(monacoRoot)['min-width']).toBe('0');
    expect(isFixedLength(effectiveDecls(monacoRoot).width)).toBe(false);
  });

  it('sizes a split pane by share of the stage, never by a px basis', () => {
    loadTwoPanes();
    const { container, getByTestId } = render(<SlidePanelViewer />);
    const panels = Array.from(container.querySelectorAll('[data-panel]')) as HTMLElement[];
    expect(panels).toHaveLength(2);
    for (const panel of panels) {
      expect(isProportionalBasis(panel.style.flexBasis), `${panel.id} flex-basis: ${panel.style.flexBasis}`).toBe(true);
    }
    // The right-hand host resolves through the same fluid chain.
    const rightChain = hostChain(getByTestId(`editor-host:${RIGHT_TAB}`));
    expect(rightChain[0].parentElement?.classList.contains(TAB_SLOT)).toBe(true);
    expect(effectiveDecls(rightChain[0]).width).toBe('100%');

    // The settled layout above hides the initial basis, so the props get their
    // own guard: react-resizable-panels reads a bare number as pixels, which
    // would hand each split pane a fixed width until the group settles.
    const props = viewerSrc.match(/<ResizablePanel\s[\s\S]*?>/)?.[0] ?? '';
    expect(props).toMatch(/defaultSize=\{`\$\{[^}]+\}%`\}/);
    expect(props).toMatch(/minSize="[^"]+%"/);
    expect(props).not.toMatch(/defaultSize=\{[0-9.]+\}/);
    expect(props).not.toMatch(/minSize=\{[0-9.]+\}/);
  });

  it('declares no fixed width on the .haru-editor-panel rule itself', () => {
    const body = ruleBody(workspaceCss, /\.haru-editor-panel\s*\{([^}]*)\}/);
    expect(body).not.toBeNull();
    const decls = parseDecls(body as string);
    expect(isFixedLength(decls.width)).toBe(false);
    expect(isFixedLength(decls['max-width'])).toBe(false);
    expect(decls['min-width']).toBe('0');
  });

  it('leaves the read-only host div on a percentage width', () => {
    // MonacoEditor.tsx is outside this task's edit scope, so its width contract
    // is asserted from source instead of restyled.
    expect(monacoSrc).toMatch(/ref=\{editorHostRef\}[^}]*width:\s*'100%'/);
    expect(monacoSrc).toMatch(/ref=\{editorHostRef\}[^}]*minWidth:\s*0/);
    // The same contract on the <Editor> itself. Read out of the ELEMENT rather
    // than through a `.{0,400}?` window between `<Editor` and the prop: the
    // one-editor refactor added an explanatory comment inside the prop list,
    // which pushed `width` past any fixed character budget without changing a
    // single thing about the width. A distance window was a proxy for "on this
    // element"; the element is now named directly - the leading newline is what
    // distinguishes the real element from the `<Editor path>` in a comment.
    const editorProps = monacoSrc.match(/<Editor\s*\n[\s\S]*?\/>/)?.[0] ?? '';
    expect(editorProps, 'no self-closing <Editor> element found').not.toBe('');
    expect(editorProps).toMatch(/\bwidth="100%"/);
    // …and it is the only `width` the element declares, so nothing later on the
    // prop list can quietly override it with pixels.
    expect(editorProps.match(/\bwidth=/g)).toHaveLength(1);
  });
});
