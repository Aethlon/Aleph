/**
 * The editor's configurable surface must actually reach `monaco.editor.create`.
 *
 * PART A of the integration work is only real if the settings store is the
 * single source of truth for the construction options - the bug these guard is
 * a settings tab that writes a persisted value no editor ever reads (the
 * previous state: MonacoEditor hardcoded fontSize/tabSize/wordWrap/…).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

// -- Worker mocks (Vite ?worker&url imports can't run in jsdom) --------------
vi.mock('../workers/editor.worker?worker&url', () => ({ default: 'mock-editor-worker' }));
vi.mock('../workers/ts.worker?worker&url', () => ({ default: 'mock-ts-worker' }));
vi.mock('../workers/json.worker?worker&url', () => ({ default: 'mock-json-worker' }));
vi.mock('../workers/css.worker?worker&url', () => ({ default: 'mock-css-worker' }));
vi.mock('../workers/html.worker?worker&url', () => ({ default: 'mock-html-worker' }));

vi.mock('../languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));
vi.mock('../../api/diagnostics', () => ({ pushDiagnostics: vi.fn().mockResolvedValue(undefined) }));

// vi.hoisted: the monacoSetup import below runs during module init (its
// bootstrap defines the static base theme), so the spies must already exist.
const spies = vi.hoisted(() => ({ defineTheme: vi.fn(), setTheme: vi.fn() }));
const defineThemeSpy = spies.defineTheme;
const setThemeSpy = spies.setTheme;

vi.mock('monaco-editor', () => ({
  editor: {
    defineTheme: spies.defineTheme,
    setTheme: spies.setTheme,
    getModel: vi.fn(() => null),
    getModels: vi.fn(() => []),
    setModelMarkers: vi.fn(),
    OverviewRulerLane: { Right: 1 },
  },
  Uri: { parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\/\//, '/') }) },
  KeyMod: { CtrlCmd: 0, Shift: 0, Alt: 0 },
  KeyCode: { KeyS: 0, KeyD: 0, KeyL: 0, KeyI: 0, Equal: 0, Minus: 0, Digit0: 0, NumpadAdd: 0, NumpadSubtract: 0 },
  MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
  languages: {
    getLanguages: vi.fn(() => []),
    CompletionItemKind: { Text: 0, Method: 1, Function: 2, Constructor: 3, Field: 4, Variable: 5 },
    SymbolKind: { Module: 1, Namespace: 2, Class: 4, Method: 5, Variable: 13 },
  },
}));

vi.mock('@monaco-editor/react', () => ({ loader: { config: vi.fn() }, default: vi.fn() }));

import { buildEditorOptions } from '../monacoSetup';
import {
  EDITOR_SETTINGS_DEFAULTS,
  EDITOR_FONT_SIZE_MIN,
  EDITOR_FONT_SIZE_MAX,
  EDITOR_LINE_HEIGHT_MIN,
  EDITOR_LINE_HEIGHT_MAX,
  EDITOR_ZOOM_MAX,
  EDITOR_ZOOM_MIN,
  editorFontPx,
  editorLineHeightPx,
  nextEditorZoom,
  type EditorSettingsSnapshot,
} from '../editorSettings';

type Options = ReturnType<typeof buildEditorOptions>;

const baseInput = {
  readOnly: false,
  reducedMotion: false,
  glyphMargin: false,
};

function build(overrides: Partial<EditorSettingsSnapshot> = {}): Options {
  return buildEditorOptions({
    ...baseInput,
    settings: { ...EDITOR_SETTINGS_DEFAULTS, ...overrides },
  });
}

beforeEach(() => {
  defineThemeSpy.mockClear();
  setThemeSpy.mockClear();
});

describe('buildEditorOptions - configurable editor surface', () => {
  it('takes typography from the settings, not from a constant', () => {
    const opts = build({ fontFamily: 'cascadia', fontSize: 17, lineHeight: 26, tabSize: 8 });
    expect(opts.fontFamily).toContain('Cascadia Code');
    expect(opts.fontSize).toBe(17);
    expect(opts.lineHeight).toBe(26);
    expect(opts.tabSize).toBe(8);
  });

  it('word wrap is a real option, not hardcoded', () => {
    // Default is 'bounded': wrap at the configured column, but never wider than
    // the viewport, so an ultrawide gets a readable measure and a laptop is not
    // letterboxed.
    expect(build().wordWrap).toBe('bounded');
    expect(build({ wordWrap: 'off' }).wordWrap).toBe('off');
    expect(build({ wordWrap: 'on' }).wordWrap).toBe('on');
  });

  it('wraps at the configured column and indents continuations', () => {
    // The stretch fix. Without an explicit column monaco picks its own, and
    // without `wrappingIndent: 'indent'` a wrapped call restarts at column zero
    // and stops reading as a block.
    expect(build().wordWrapColumn).toBe(EDITOR_SETTINGS_DEFAULTS.wordWrapColumn);
    expect(build().wrappingIndent).toBe('indent');
  });

  it('render whitespace, sticky scroll and bracket guides follow the settings', () => {
    expect(build().renderWhitespace).toBe('selection');
    expect(build({ renderWhitespace: 'all' }).renderWhitespace).toBe('all');

    expect(build({ stickyScroll: false }).stickyScroll).toEqual({ enabled: false });
    expect(build({ stickyScroll: true }).stickyScroll).toEqual({ enabled: true });

    const guidesOff = build({ bracketGuides: 'none' }).guides;
    expect(guidesOff?.bracketPairs).toBe(false);
    expect(guidesOff?.highlightActiveBracketPair).toBe(false);
    const guidesOn = build({ bracketGuides: 'bracketPairs' }).guides;
    expect(guidesOn?.bracketPairs).toBe('active');
    expect(guidesOn?.highlightActiveBracketPair).toBe(true);
  });

  it('minimap is a real option and is driven by the persisted setting', () => {
    const on = build({ minimap: true });
    const off = build({ minimap: false });
    expect((on.minimap as { enabled: boolean }).enabled).toBe(true);
    expect((off.minimap as { enabled: boolean }).enabled).toBe(false);
  });

  it('turns code lens on - monaco defaults it off, so a provider alone draws nothing', () => {
    // Not settings-driven on purpose: the lens is index-derived decoration, and
    // a toggle nobody asked for is a second source of truth to keep in sync.
    expect(build().codeLens).toBe(true);
    expect(build({ minimap: false, inlayHints: false }).codeLens).toBe(true);
  });

  it('editor zoom scales font size and line height together', () => {
    const zoomed = build({ fontSize: 13, lineHeight: 21, editorZoom: 1.5 });
    expect(zoomed.fontSize).toBe(20);      // 13 * 1.5
    expect(zoomed.lineHeight).toBe(32);    // 21 * 1.5
    const out = build({ fontSize: 13, lineHeight: 21, editorZoom: 0.6 });
    expect(out.fontSize).toBe(8);
    expect(out.lineHeight).toBe(13);
  });

  it('line height never collapses below the font size', () => {
    const squashed = build({ fontSize: 24, lineHeight: 12, editorZoom: 1 });
    expect(squashed.lineHeight).toBeGreaterThanOrEqual(squashed.fontSize ?? 0);
  });

  it('inlay hints are an option, driven by the persisted setting', () => {
    expect(build({ inlayHints: true }).inlayHints).toEqual({ enabled: 'on' });
    expect(build({ inlayHints: false }).inlayHints).toEqual({ enabled: 'off' });
  });

  it('multi-cursor and column selection are enabled for multi-cursor editing', () => {
    const opts = build();
    expect(opts.multiCursorModifier).toBe('alt');
    expect(opts.columnSelection).toBe(true);
    expect(opts.multiCursorMergeOverlapping).toBe(true);
  });

  it('line-number clicks select lines (the option gating Monaco core LineSelect)', () => {
    // Explicit, not inherited: selectOnLineNumbers gates the gutter dispatch
    // that makes a line-number press select the whole line.
    expect(build().selectOnLineNumbers).toBe(true);
  });

  it('monaco owns no context menu - the HARU one is wired through onContextMenu', () => {
    expect(build().contextmenu).toBe(false);
  });

  it('readOnly and reduced motion are threaded through as arguments', () => {
    const opts = buildEditorOptions({
      ...baseInput,
      settings: EDITOR_SETTINGS_DEFAULTS,
      readOnly: true,
      reducedMotion: true,
    });
    expect(opts.readOnly).toBe(true);
    expect(opts.cursorSmoothCaretAnimation).toBe('off');
    expect(opts.glyphMargin).toBe(false);
  });

  it('never passes a dimension to layout(), and keeps automaticLayout on', () => {
    // A stale explicit width desyncs the gutter from the content layer.
    const opts = build();
    expect(opts.automaticLayout).toBe(true);
    expect(opts).not.toHaveProperty('width');
    expect(opts).not.toHaveProperty('height');
  });

  it('carries no invalid construction option keys', () => {
    // showFlingCursor is not an IStandaloneEditorConstructionOptions key in
    // monaco 0.56; adding it broke tsc last time.
    expect(build()).not.toHaveProperty('showFlingCursor');
  });
});

describe('editor zoom steps', () => {
  it('moves by 10% and clamps at both ends', () => {
    expect(nextEditorZoom(1, 1)).toBeCloseTo(1.1, 5);
    expect(nextEditorZoom(1, -1)).toBeCloseTo(0.9, 5);
    expect(nextEditorZoom(EDITOR_ZOOM_MAX, 1)).toBe(EDITOR_ZOOM_MAX);
    expect(nextEditorZoom(EDITOR_ZOOM_MIN, -1)).toBe(EDITOR_ZOOM_MIN);
  });
});

describe('editor size bounds', () => {
  it('shares the app-wide 9-22px text scale', () => {
    expect(EDITOR_FONT_SIZE_MIN).toBe(9);
    expect(EDITOR_FONT_SIZE_MAX).toBe(22);
  });

  it('the defaults are inside the range the settings controls express', () => {
    expect(EDITOR_SETTINGS_DEFAULTS.fontSize).toBeGreaterThanOrEqual(EDITOR_FONT_SIZE_MIN);
    expect(EDITOR_SETTINGS_DEFAULTS.fontSize).toBeLessThanOrEqual(EDITOR_FONT_SIZE_MAX);
    expect(EDITOR_SETTINGS_DEFAULTS.lineHeight).toBeGreaterThanOrEqual(EDITOR_LINE_HEIGHT_MIN);
    expect(EDITOR_SETTINGS_DEFAULTS.lineHeight).toBeLessThanOrEqual(EDITOR_LINE_HEIGHT_MAX);
  });

  it('18px is still reachable down to ~11px by zooming out, so no size is lost', () => {
    // The reason the floor could move: zoom is the second knob, and it covers
    // exactly the small end the floor gives up.
    expect(Math.round(EDITOR_SETTINGS_DEFAULTS.fontSize * EDITOR_ZOOM_MIN)).toBeLessThanOrEqual(12);
  });

  it('a line height below the font size can never be built', () => {
    const squashed = build({ fontSize: EDITOR_FONT_SIZE_MAX, lineHeight: EDITOR_LINE_HEIGHT_MIN });
    expect(squashed.lineHeight).toBeGreaterThan(squashed.fontSize ?? 0);
  });
});

describe('the settings preview and monaco agree on the size', () => {
  // The preview is a styled sample rather than a second monaco, so the formula
  // is written twice - once in the tab, once in buildEditorOptions. If they
  // drift, the preview is a lie about the setting it exists to demonstrate.
  const cases: Partial<EditorSettingsSnapshot>[] = [
    {},
    { fontSize: 18 },
    { fontSize: 32 },
    { fontSize: 20, editorZoom: 1.5 },
    { fontSize: 24, lineHeight: 20, editorZoom: 0.6 },
    { fontSize: 18, lineHeight: 56, editorZoom: 1.8 },
  ];

  it.each(cases)('preview font size matches for %o', (override) => {
    const settings = { ...EDITOR_SETTINGS_DEFAULTS, ...override };
    expect(editorFontPx(settings)).toBe(build(override).fontSize);
  });

  it.each(cases)('preview line height matches for %o', (override) => {
    const settings = { ...EDITOR_SETTINGS_DEFAULTS, ...override };
    expect(editorLineHeightPx(settings)).toBe(build(override).lineHeight);
  });
});

describe('find & replace is themed in every theme definition', () => {
  const FIND_KEYS = [
    'editorWidget.background',
    'editorWidget.foreground',
    'editorWidget.border',
    'editorFindWidget.background',
    'editorFindWidget.foreground',
    'editorFindWidgetEditor.findMatchBackground',
    'editorFindMatchBackground',
    'editorFindMatchHighlightBackground',
    'editorFindRangeHighlight.background',
    'findWidget.background',
    'findWidget.findMatchBackground',
    'findWidget.toggleButton.background',
  ];

  it('the module-init base theme carries every find/widget colour key', async () => {
    vi.resetModules();
    defineThemeSpy.mockClear();
    await import('../monacoSetup');

    const base = defineThemeSpy.mock.calls[0]?.[1] as
      | { colors?: Record<string, string> }
      | undefined;
    expect(base, 'module init must define a base theme').toBeTruthy();
    for (const key of FIND_KEYS) {
      expect(base?.colors?.[key], `base theme is missing ${key}`).toMatch(/^#[0-9a-f]{6}$/i);
    }
  });

  it('the refined theme (applyHaruTheme) carries the same keys', async () => {
    const { applyHaruTheme } = await import('../monacoSetup');
    defineThemeSpy.mockClear();
    applyHaruTheme();

    const refined = defineThemeSpy.mock.calls[0]?.[1] as
      | { colors?: Record<string, string> }
      | undefined;
    expect(refined, 'applyHaruTheme must define a theme').toBeTruthy();
    for (const key of FIND_KEYS) {
      expect(refined?.colors?.[key], `refined theme is missing ${key}`).toMatch(/^#[0-9a-f]{6}$/i);
    }
  });
});

describe('editor highlight ladder is themed in every theme definition', () => {
  // The full rung list: selection/active/idle, occurrence + selection
  // highlight, find current/other, range/hover, bracket match, and the
  // minimap + overview-ruler repeats. A missing key here is not cosmetic --
  // Monaco falls back to its own defaults, whose find colours are the
  // saturated orange (#EA5C00 / #d18616) this ladder exists to replace.
  const HIGHLIGHT_KEYS = [
    'editor.selectionBackground',
    'editor.selectionBorder',
    'editor.inactiveSelectionBackground',
    'editor.selectionHighlightBackground',
    'editor.selectionHighlightBorder',
    'editor.wordHighlightBackground',
    'editor.wordHighlightBorder',
    'editor.wordHighlightTextBackground',
    'editor.wordHighlightTextBorder',
    'editor.wordHighlightStrongBackground',
    'editor.wordHighlightStrongBorder',
    'editor.findMatchBackground',
    'editor.findMatchBorder',
    'editor.findMatchHighlightBackground',
    'editor.findMatchHighlightBorder',
    'editor.rangeHighlightBackground',
    'editor.findRangeHighlightBackground',
    'editor.hoverHighlightBackground',
    'editor.bracketMatch.background',
    'editor.bracketMatch.border',
    'minimap.selectionHighlight',
    'minimap.selectionOccurrenceHighlight',
    'minimap.findMatchHighlight',
    'editorOverviewRuler.findMatchForeground',
    'editorOverviewRuler.selectionHighlightForeground',
    'editorOverviewRuler.wordHighlightForeground',
    'editorOverviewRuler.wordHighlightTextForeground',
    'editorOverviewRuler.wordHighlightStrongForeground',
  ];

  it('the module-init base theme carries every highlight key', async () => {
    vi.resetModules();
    defineThemeSpy.mockClear();
    await import('../monacoSetup');

    const base = defineThemeSpy.mock.calls[0]?.[1] as
      | { colors?: Record<string, string> }
      | undefined;
    expect(base, 'module init must define a base theme').toBeTruthy();
    for (const key of HIGHLIGHT_KEYS) {
      expect(base?.colors?.[key], `base theme is missing ${key}`).toMatch(/^#[0-9a-f]{6}$/i);
    }
    // Minimap selection repeats the active editor selection exactly.
    expect(base?.colors?.['minimap.selectionHighlight']).toBe(base?.colors?.['editor.selectionBackground']);
  });

  it('the refined theme (applyHaruTheme) carries the same keys', async () => {
    const { applyHaruTheme } = await import('../monacoSetup');
    defineThemeSpy.mockClear();
    applyHaruTheme();

    const refined = defineThemeSpy.mock.calls[0]?.[1] as
      | { colors?: Record<string, string> }
      | undefined;
    expect(refined, 'applyHaruTheme must define a theme').toBeTruthy();
    for (const key of HIGHLIGHT_KEYS) {
      expect(refined?.colors?.[key], `refined theme is missing ${key}`).toMatch(/^#[0-9a-f]{6}$/i);
    }
    expect(refined?.colors?.['minimap.selectionHighlight']).toBe(refined?.colors?.['editor.selectionBackground']);
  });
});
