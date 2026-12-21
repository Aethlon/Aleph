/**
 * Monaco follows the app theme, and big files get cheap decorations.
 *
 * The theme name is the contract between `applyHaruTheme` and every
 * `<Editor theme={activeHaruThemeName()}>`: it must name the app theme that is
 * on screen, and re-applying an unchanged theme must not define (and leak) a
 * new one. The options half pins the large-file policy: expensive decorations
 * off, semantic tokens still enabled (they are async, never a paint gate).
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('../workers/editor.worker?worker&url', () => ({ default: 'mock-editor-worker' }));
vi.mock('../workers/ts.worker?worker&url', () => ({ default: 'mock-ts-worker' }));
vi.mock('../workers/json.worker?worker&url', () => ({ default: 'mock-json-worker' }));
vi.mock('../workers/css.worker?worker&url', () => ({ default: 'mock-css-worker' }));
vi.mock('../workers/html.worker?worker&url', () => ({ default: 'mock-html-worker' }));
vi.mock('../languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));
vi.mock('../../api/diagnostics', () => ({
  pushDiagnostics: vi.fn().mockResolvedValue(undefined),
}));

const spies = vi.hoisted(() => ({ defineTheme: vi.fn(), setTheme: vi.fn() }));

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
  KeyMod: { CtrlCmd: 0 },
  KeyCode: { KeyS: 0 },
  MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
  languages: {
    getLanguages: vi.fn(() => []),
    CompletionItemKind: { Text: 0, Method: 1, Function: 2, Constructor: 3, Field: 4, Variable: 5 },
    SymbolKind: { Module: 1, Namespace: 2, Class: 4, Method: 5, Variable: 13 },
  },
}));

vi.mock('@monaco-editor/react', () => ({ loader: { config: vi.fn() }, default: vi.fn() }));

import {
  applyHaruTheme,
  activeHaruThemeName,
  buildEditorOptions,
  EDITOR_HIGHLIGHT_LADDER,
  isLargeFile,
  LARGE_FILE_CHAR_THRESHOLD,
  LARGE_FILE_LINE_THRESHOLD,
  LARGE_FILE_MAX_TOKENIZATION_LINE_LENGTH,
  MAX_TOKENIZATION_LINE_LENGTH,
} from '../monacoSetup';
import monacoSetupRaw from '../monacoSetup.ts?raw';
import { ensureChatSyntaxPalette, resetChatSyntaxPaletteForTests } from '../syntaxPalette';
import { EDITOR_SETTINGS_DEFAULTS } from '../editorSettings';

const TOKENS: Record<string, string> = {
  '--bg-deep': '#0d0d0b',
  '--bg-base': '#12161a',
  '--bg-surface': '#171c21',
  '--bg-panel': '#1d2329',
  '--text-main': '#e8edf2',
  '--text-muted': '#b0bac5',
  '--text-dim': '#6f7c8a',
  '--text-faint': '#56626f',
  '--accent': '#6fb897',
  '--accent-2': '#c2b8a8',
  '--success': '#5ec490',
  '--warning': '#fbbf24',
  '--info': '#60a5fa',
  '--error': '#f87171',
  '--border': '#28313a',
  '--border-strong': '#38434e',
  '--border-subtle': '#232b33',
  '--syntax-comment': '#6f7c8a',
  '--syntax-keyword': '#bb9af7',
  '--syntax-string': '#9ece6a',
  '--syntax-number': '#ff9e64',
  '--syntax-type': '#7dcfff',
  '--syntax-function': '#7aa2f7',
  '--sem-parameter': '#d5dbe8',
  '--sem-property': '#cfe3d8',
  '--sem-operator': '#a7b3c0',
  '--sem-function': '#7aa2f7',
  '--sem-method': '#8fb4f8',
  '--sem-type': '#7dcfff',
  '--sem-constant': '#ff9e64',
  '--sem-namespace': '#9aa8bd',
  '--sem-decorator': '#d6b26a',
  '--sem-macro': '#c99df0',
  '--sem-modifier': '#8a97a5',
  '--sem-library': '#9aa7b4',
};

const toRgb = (hex: string): string => {
  const n = parseInt(hex.replace('#', ''), 16);
  return `rgb(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255})`;
};

const realGetComputedStyle = window.getComputedStyle.bind(window);

beforeEach(() => {
  spies.defineTheme.mockClear();
  spies.setTheme.mockClear();
  resetChatSyntaxPaletteForTests();
  vi.stubGlobal('getComputedStyle', (el: Element) => {
    const style = realGetComputedStyle(el);
    return new Proxy(style, {
      get(target, prop) {
        if (prop === 'getPropertyValue') {
          return (name: string) => TOKENS[name] ?? realGetComputedStyle(el).getPropertyValue(name);
        }
        const v = Reflect.get(target, prop);
        return typeof v === 'function' ? v.bind(target) : v;
      },
      set(target, prop, value) {
        if (prop === 'color' && typeof value === 'string') {
          Reflect.set(target, prop, TOKENS[value] ? toRgb(TOKENS[value]) : value);
          return true;
        }
        return Reflect.set(target, prop, value);
      },
    });
  });
});

function lastTheme(): { rules?: { token: string; foreground?: string }[] } {
  const calls = spies.defineTheme.mock.calls;
  return (calls[calls.length - 1]?.[1] ?? {}) as { rules?: { token: string; foreground?: string }[] };
}

function lastThemeColors(): Record<string, string> {
  const calls = spies.defineTheme.mock.calls;
  const theme = (calls[calls.length - 1]?.[1] ?? {}) as { colors?: Record<string, string> };
  return theme.colors ?? {};
}

function rgbChannels(hex: string): [number, number, number] {
  const n = parseInt(hex.replace('#', ''), 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

/** Recover the blend share alpha() baked into `out` (over vs canvas), per channel. */
function blendShare(out: string, over: string, bg: string): number {
  const o = rgbChannels(out);
  const t = rgbChannels(over);
  const b = rgbChannels(bg);
  const shares: number[] = [];
  for (let i = 0; i < 3; i++) {
    const denom = t[i] - b[i];
    if (Math.abs(denom) > 10) shares.push((o[i] - b[i]) / denom);
  }
  expect(shares.length, `cannot recover blend share for ${out} over ${over}/${bg}`).toBeGreaterThan(0);
  return shares.reduce((sum, s) => sum + s, 0) / shares.length;
}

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
] as const;

describe('Monaco theme follows the app theme', () => {
  it('names the theme after the active app theme', () => {
    document.documentElement.className = 'theme-dracula';
    applyHaruTheme();
    expect(activeHaruThemeName()).toMatch(/^haru-dracula-[a-z0-9]+$/);
  });

  it('re-applies only when the theme actually changed', () => {
    document.documentElement.className = 'theme-nord';
    applyHaruTheme();
    expect(spies.defineTheme).toHaveBeenCalledTimes(1);
    applyHaruTheme();
    applyHaruTheme();
    expect(spies.defineTheme, 'an unchanged theme was redefined').toHaveBeenCalledTimes(1);

    document.documentElement.className = 'theme-github-dark';
    applyHaruTheme();
    expect(spies.defineTheme).toHaveBeenCalledTimes(2);
    expect(activeHaruThemeName()).toMatch(/^haru-github-dark-/);
  });

  it('publishes the same palette to the chat CSS layer', () => {
    document.documentElement.className = 'theme-tokyo-night';
    applyHaruTheme();
    const keywordRule = lastTheme().rules?.find((rule) => rule.token === 'keyword');
    expect(keywordRule?.foreground).toMatch(/^#[0-9a-f]{6}$/i);
    expect(document.documentElement.style.getPropertyValue('--syn-keyword')).toBe(
      keywordRule?.foreground,
    );
    ensureChatSyntaxPalette();
    expect(document.documentElement.style.getPropertyValue('--syn-comment')).toMatch(
      /^#[0-9a-f]{6}$/i,
    );
  });
});

describe('editor highlight ladder (theme colours)', () => {
  // applyHaruTheme is memoised on the token signature and beforeEach clears
  // the defineTheme spy, so each test applies a DIFFERENT app theme —
  // re-applying the same one would define nothing and read an empty spy.
  const THEME_CLASSES = ['theme-dark', 'theme-midnight', 'theme-nord', 'theme-dracula', 'theme-obsidian', 'theme-catppuccin'];
  let themeIndex = 0;
  const applyTheme = () => {
    document.documentElement.className = THEME_CLASSES[themeIndex++ % THEME_CLASSES.length];
    applyHaruTheme();
    return lastThemeColors();
  };

  it('carries every highlight key as a solid hex, none transparent', () => {
    const colors = applyTheme();
    for (const key of HIGHLIGHT_KEYS) {
      expect(colors[key], `missing highlight key ${key}`).toMatch(/^#[0-9a-f]{6}$/i);
    }
  });

  it('keeps the editor foreground unchanged for selected text', () => {
    const colors = applyTheme();
    expect(colors['editor.foreground']).toBe(TOKENS['--text-main']);
  });

  it('blends each rung at the ladder share of its theme token', () => {
    const colors = applyTheme();
    const bg = TOKENS['--bg-base'];
    const cases: ReadonlyArray<readonly [string, string, number]> = [
      ['editor.selectionBackground', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.selection],
      // Inactive selection is a TEXT wash, not accent — the rung that keeps an
      // unfocused selection from competing with the caret.
      ['editor.inactiveSelectionBackground', TOKENS['--text-main'], EDITOR_HIGHLIGHT_LADDER.selectionIdle],
      ['editor.selectionHighlightBackground', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.occurrence],
      ['editor.wordHighlightBackground', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.occurrence],
      ['editor.wordHighlightTextBackground', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.occurrence],
      ['editor.wordHighlightStrongBackground', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.occurrenceStrong],
      ['editor.findMatchBackground', TOKENS['--warning'], EDITOR_HIGHLIGHT_LADDER.findActive],
      ['editor.findMatchHighlightBackground', TOKENS['--warning'], EDITOR_HIGHLIGHT_LADDER.findMatch],
      ['editor.rangeHighlightBackground', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.range],
      ['editor.hoverHighlightBackground', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.range],
      ['editor.bracketMatch.background', TOKENS['--accent'], EDITOR_HIGHLIGHT_LADDER.occurrenceStrong],
    ];
    for (const [key, over, share] of cases) {
      const measured = blendShare(colors[key], over, bg);
      expect(measured, `${key} share`).toBeGreaterThanOrEqual(share - 0.025);
      expect(measured, `${key} share`).toBeLessThanOrEqual(share + 0.025);
    }
  });

  it('gives the active selection a solid accent edge and 1px borders where Monaco supports them', () => {
    const colors = applyTheme();
    expect(colors['editor.selectionBorder']).toBe(TOKENS['--accent']);
    expect(colors['editor.bracketMatch.border']).toBe(TOKENS['--accent']);
    expect(colors['editor.findMatchBorder']).toBe(TOKENS['--warning']);
    for (const key of ['editor.wordHighlightBorder', 'editor.selectionHighlightBorder'] as const) {
      const share = blendShare(colors[key], TOKENS['--accent'], TOKENS['--bg-base']);
      expect(share, `${key} must read as a solid edge, not a wash`).toBeGreaterThanOrEqual(0.4);
    }
  });

  it('repeats the editor fills in the minimap and overview ruler (no Monaco orange defaults)', () => {
    const colors = applyTheme();
    expect(colors['minimap.selectionHighlight']).toBe(colors['editor.selectionBackground']);
    expect(colors['minimap.selectionOccurrenceHighlight']).toBe(colors['editor.selectionHighlightBackground']);
    expect(colors['minimap.findMatchHighlight']).toBe(colors['editor.findMatchHighlightBackground']);
    expect(colors['editorOverviewRuler.findMatchForeground']).toBe(colors['editor.findMatchBackground']);
    // Monaco's unthemed defaults (#d18616 ruler ticks, #EA5C00 other matches)
    // must not survive anywhere in the ladder.
    for (const key of HIGHLIGHT_KEYS) {
      expect(colors[key].toLowerCase(), `${key} still carries a Monaco default`).not.toContain('d18616');
      expect(colors[key].toLowerCase(), `${key} still carries a Monaco default`).not.toContain('ea5c00');
    }
  });

  it('derives every ladder key from theme tokens — no raw hex literals in the source', () => {
    for (const key of HIGHLIGHT_KEYS) {
      const literal = new RegExp(`'${key.replace('.', '\\.')}'\\s*:\\s*#[0-9a-f]{3,8}\\b`, 'i');
      expect(monacoSetupRaw, `${key} is a hardcoded hex in monacoSetup.ts`).not.toMatch(literal);
      const transparent = new RegExp(`'${key.replace('.', '\\.')}'\\s*:\\s*'transparent'`);
      expect(monacoSetupRaw, `${key} is transparent in monacoSetup.ts`).not.toMatch(transparent);
    }
    // The widget-side duplicates in overlayColors follow the same ladder.
    for (const key of [
      'findWidget.findMatchBackground',
      'findWidget.findMatchHighlightBackground',
      'editorFindMatchBackground',
      'editorFindMatchHighlightBackground',
      'editorFindRangeHighlight.background',
      'peekViewEditor.matchHighlightBackground',
      'peekViewResult.selectionBackground',
    ]) {
      const literal = new RegExp(`'${key.replace(/\./g, '\\.')}'\\s*:\\s*#[0-9a-f]{3,8}\\b`, 'i');
      expect(monacoSetupRaw, `${key} is a hardcoded hex in monacoSetup.ts`).not.toMatch(literal);
    }
  });
});

describe('large-file editor options', () => {
  const build = (largeFile: boolean) =>
    buildEditorOptions({
      settings: EDITOR_SETTINGS_DEFAULTS,
      readOnly: false,
      reducedMotion: false,
      glyphMargin: false,
      largeFile,
    });

  it('caps tokenization and drops expensive decorations on a large model', () => {
    const large = build(true);
    expect(large.maxTokenizationLineLength).toBe(LARGE_FILE_MAX_TOKENIZATION_LINE_LENGTH);
    expect(large.bracketPairColorization).toEqual({ enabled: false });
    expect(large.codeLens).toBe(false);
    expect(large.occurrencesHighlight).toBe('off');
    expect(large.folding).toBe(false);
    expect(large.colorDecorators).toBe(false);
    expect(large.stickyScroll).toEqual({ enabled: false });
  });

  it('keeps the normal surface for ordinary files', () => {
    const normal = build(false);
    expect(normal.maxTokenizationLineLength).toBe(MAX_TOKENIZATION_LINE_LENGTH);
    expect(normal.bracketPairColorization).toEqual({ enabled: true });
    expect(normal.codeLens).toBe(true);
    expect(normal.occurrencesHighlight).toBe('singleFile');
    expect(normal.folding).toBe(true);
  });

  it('never turns semantic tokens off - they are async, not a paint gate', () => {
    expect(build(true)['semanticHighlighting.enabled']).toBe(true);
    expect(build(false)['semanticHighlighting.enabled']).toBe(true);
  });

  it('drops the minimap and word-based suggestions on a large model', () => {
    const large = build(true);
    expect(large.minimap?.enabled).toBe(false);
    expect(large.wordBasedSuggestions).toBe('off');

    const normal = build(false);
    expect(normal.minimap?.enabled).toBe(EDITOR_SETTINGS_DEFAULTS.minimap);
    expect(normal.wordBasedSuggestions).toBe('currentDocument');
  });

  it('draws the large-file boundary at the thresholds, not before them', () => {
    expect(isLargeFile(LARGE_FILE_LINE_THRESHOLD, 0)).toBe(false);
    expect(isLargeFile(LARGE_FILE_LINE_THRESHOLD + 1, 0)).toBe(true);
    expect(isLargeFile(0, LARGE_FILE_CHAR_THRESHOLD)).toBe(false);
    expect(isLargeFile(0, LARGE_FILE_CHAR_THRESHOLD + 1)).toBe(true);
    expect(isLargeFile(120, 4_000)).toBe(false);
  });
});
