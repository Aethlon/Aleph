// Monaco bootstrap: bundling (no CDN), web workers, theme sync with the
// 16 HARU themes, and LSP providers wired to the Rust proxy.
import * as monaco from 'monaco-editor';
import { loader } from '@monaco-editor/react';
import editorWorkerUrl from './workers/editor.worker?worker&url';
import tsWorkerUrl from './workers/ts.worker?worker&url';
import jsonWorkerUrl from './workers/json.worker?worker&url';
import cssWorkerUrl from './workers/css.worker?worker&url';
import htmlWorkerUrl from './workers/html.worker?worker&url';
import { getLspClient, LSP_SEMANTIC_TOKEN_TYPES, SEMANTIC_TOKEN_LEGEND, SEMANTIC_TOKEN_THEME_VARS, semanticTokenSaturate, type CodeActionRequest } from '../lsp/lspClient';
import { useLspStore, type LspDiagnostic } from '../lsp/lspStore';
import {
  applyWorkspaceEdit,
  normalizeWorkspaceEdit,
  uriToFsPath,
} from '../lsp/workspaceEdit';
import { buildCodeLenses, fetchCodeLensSymbols } from './codeLens';
import { ensureEditorCommands } from './editorCommands';
import { useEditorSettings, editorFontStack, type EditorSettingsSnapshot } from './editorSettings';
import { useStore } from '../../store';
import { registerTomlLanguage } from './languages/toml';
import { registerExtraLanguages } from './languages/extraLanguages';
import { defineWordlistLanguage } from './languages/wordlistMonarch';
import {
  buildSyntaxPalette,
  clearResolvedColorCache,
  cssVar,
  ensureContrast,
  hexToRgb,
  isLightDocument,
  monacoRulesFromPalette,
  neutralHex,
  readCssVars,
  resolveColor,
  rgbToHex,
  vibrantize,
  type NeutralKey,
  type SyntaxPalette,
} from './syntaxPalette';

// Re-exported: callers and tests have always reached the colour normaliser
// through this module, and it is still this module's theme pipeline.
export { resolveColor };

// NOTE: `editorCommands` imports back from here (pathToUri/extForName), so this
// is a static cycle. It is safe because neither module touches the other while
// it is initialising - but that means `ensureEditorCommands()` must NOT run at
// module scope here: `seeded` in editorCommands is still in its temporal dead
// zone at that point. It is called from registerLspProviders instead, by which
// time both modules are fully evaluated.

// Pure path/extension helpers live in `editorPaths.ts` (which imports nothing)
// so agent-window modules can use them without pulling Monaco into the ADE
// bundle. Re-exported here because IDE callers and tests import them through
// this module.
import { extForName, pathToUri } from './editorPaths';
export { extForName, pathToUri };

type MonacoGlobal = typeof globalThis & { MonacoEnvironment?: monaco.Environment };

function workerUrlForLabel(label: string): string {
  switch (label) {
    case 'json':         return jsonWorkerUrl;
    case 'css': case 'scss': case 'less': return cssWorkerUrl;
    case 'html': case 'handlebars': case 'razor': return htmlWorkerUrl;
    case 'typescript': case 'javascript': return tsWorkerUrl;
    default:             return editorWorkerUrl;
  }
}

(self as MonacoGlobal).MonacoEnvironment = {
  getWorker(_workerId: string, label: string) {
    return new Worker(workerUrlForLabel(label), { type: 'module' });
  },
  // monaco's StandaloneWebWorkerService.getWorkerUrl() throws without this, then
  // falls back to a blob/data bootstrap that imports monaco's own
  // webWorkerBootstrap.js by relative path. Inside a bundle that specifier is
  // unresolvable ("base scheme isn't hierarchical") and the editor worker never
  // starts. Returning the already-bundled worker asset skips the bootstrap.
  getWorkerUrl(_workerId: string, label: string) {
    return workerUrlForLabel(label);
  },
};

loader.config({ monaco });

// Declared here, not beside `ensureBuiltinLanguages` further down: that call
// below runs during this module's evaluation, and a `let` further down would
// still be in its temporal dead zone at that point. Same trap as the
// `editorCommands` `seeded` note at the top of this file.
let builtinsRegistered = false;

// Top-100 language coverage: register languages the monaco bundle lacks
// (TOML, Haskell, Zig, Erlang, GLSL, …). Runs before the language-id cache
// is ever populated, so safeLanguageId() sees them.
//
// Guarded rather than called straight, because `registerExtensionLanguage`
// below has to be able to ask "is this id free?" and the honest answer needs
// HARU's own languages registered first. A sync that registers extension
// languages runs from a React effect and can therefore reach this before this
// module's body has finished on a cold chunk load. Both registrations already
// check for themselves, so a second call costs two `getLanguages()` reads.
ensureBuiltinLanguages();

// -- openedPaths - tracks which file URIs have been sent textDocument/didOpen -
// Exported so resetEditorSession() and MonacoEditor.tsx (task 6) can share it.
export const openedPaths = new Set<string>();

// -- Theme identity -----------------------------------------------------------
// The theme name encodes both the app theme and a hash of the values it was
// built from, so switching back to a theme reuses the definition monaco already
// holds, and a palette that did not change never redefines anything.
let currentThemeName = '';
let staticThemeDefined = false;
let appliedThemeSignature: string | null = null;

export function activeHaruThemeName(): string {
  return currentThemeName || 'haru-static-dark';
}

export function isLightTheme(): boolean {
  return isLightDocument();
}

function alpha(hex: string, a: number, bgHex: string): string {
  const c = hexToRgb(hex);
  const bg = hexToRgb(bgHex);
  if (!c || !bg) return hex;
  return rgbToHex(
    c.r * a + bg.r * (1 - a),
    c.g * a + bg.g * (1 - a),
    c.b * a + bg.b * (1 - a),
  );
}

/**
 * The editor highlight ladder — every selection/occurrence/find/range wash in
 * both theme definitions, as shares blended over the editor canvas.
 *
 * One rung per layer, derived from the theme's own tokens (accent, warning,
 * text) so all 20 themes stay coherent and selected text keeps its foreground
 * at a measured 5.35:1 worst case. This replaces the previous per-key
 * constants (selection 42% here and 46% in editor-overlays.css authoritative
 * CSS, word-highlight-strong 26%, find 35%/20%) plus two Monaco defaults
 * HARU never overrode — `editorOverviewRuler.findMatchForeground` #d18616 and
 * the minimap colour chain hanging off it — which together painted saturated
 * orange blocks over every occurrence/find match and again in the minimap.
 * The CSS tokens in foundation.css (--editor-*) carry the same shares for
 * DOM surfaces; themePalettes.test.ts asserts the two cannot drift apart in
 * effect (shares per theme, contrast bounds).
 *
 * Border alphas are edge rungs, not fills: they only have to read as a solid
 * 1px outline (Monaco draws word/selection-highlight borders from these).
 */
export const EDITOR_HIGHLIGHT_LADDER = {
  /** Active selection wash (accent). The 1px solid edge is accent itself. */
  selection: 0.2,
  /** Inactive selection wash (text-main, deliberately not accent). */
  selectionIdle: 0.09,
  /** Occurrence / word / selection-highlight wash (accent). */
  occurrence: 0.11,
  /** Write-access occurrence + bracket match wash (accent). */
  occurrenceStrong: 0.12,
  /** Non-current find matches (warning). */
  findMatch: 0.25,
  /** Current find match only (warning) — the one match a stronger fill serves. */
  findActive: 0.45,
  /** Search-range limit, hover range (accent). */
  range: 0.06,
  occurrenceBorder: 0.45,
  occurrenceStrongBorder: 0.55,
  findBorder: 0.45,
} as const;

/**
 * Theme colours for every highlight layer, shared by the static base theme
 * and the refined theme so the two definitions can never disagree. Minimap
 * and overview-ruler markers repeat the editor fills explicitly: Monaco's
 * defaults chain minimap.* off editor.* but its overview-ruler find colour
 * is a fixed saturated orange, which is exactly the minimap half of the bug.
 */
function editorHighlightColors(p: {
  accent: string; warning: string; fg: string; bg: string;
}): Record<string, string> {
  const L = EDITOR_HIGHLIGHT_LADDER;
  const selection = alpha(p.accent, L.selection, p.bg);
  const occurrence = alpha(p.accent, L.occurrence, p.bg);
  const occurrenceStrong = alpha(p.accent, L.occurrenceStrong, p.bg);
  const occurrenceEdge = alpha(p.accent, L.occurrenceBorder, p.bg);
  const occurrenceStrongEdge = alpha(p.accent, L.occurrenceStrongBorder, p.bg);
  const findActive = alpha(p.warning, L.findActive, p.bg);
  const findMatch = alpha(p.warning, L.findMatch, p.bg);
  const range = alpha(p.accent, L.range, p.bg);
  return {
    'editor.selectionBackground': selection,
    // Edge colour of the ladder. Monaco standalone registers no border key
    // for the selection itself (the visible edge is the CSS inset in
    // editor-overlays.css); kept so the snapshot states the edge explicitly.
    'editor.selectionBorder': p.accent,
    'editor.inactiveSelectionBackground': alpha(p.fg, L.selectionIdle, p.bg),
    'editor.selectionHighlightBackground': occurrence,
    'editor.selectionHighlightBorder': occurrenceEdge,
    'editor.wordHighlightBackground': occurrence,
    'editor.wordHighlightBorder': occurrenceEdge,
    'editor.wordHighlightTextBackground': occurrence,
    'editor.wordHighlightTextBorder': occurrenceEdge,
    'editor.wordHighlightStrongBackground': occurrenceStrong,
    'editor.wordHighlightStrongBorder': occurrenceStrongEdge,
    'editor.findMatchBackground': findActive,
    'editor.findMatchBorder': p.warning,
    'editor.findMatchHighlightBackground': findMatch,
    'editor.findMatchHighlightBorder': alpha(p.warning, L.findBorder, p.bg),
    'editor.rangeHighlightBackground': range,
    'editor.findRangeHighlightBackground': range,
    'editor.hoverHighlightBackground': range,
    'editor.bracketMatch.background': occurrenceStrong,
    'editor.bracketMatch.border': p.accent,
    // Minimap markers repeat the editor fills (selection matches active).
    'minimap.selectionHighlight': selection,
    'minimap.selectionOccurrenceHighlight': occurrence,
    'minimap.findMatchHighlight': findMatch,
    'editorOverviewRuler.findMatchForeground': findActive,
    'editorOverviewRuler.selectionHighlightForeground': occurrenceEdge,
    'editorOverviewRuler.wordHighlightForeground': occurrenceEdge,
    'editorOverviewRuler.wordHighlightTextForeground': occurrenceEdge,
    'editorOverviewRuler.wordHighlightStrongForeground': occurrenceStrongEdge,
  };
}

/** The app theme id currently on <html> (custom slots included). */
function appThemeKey(): string {
  const cls = typeof document === 'undefined'
    ? ''
    : [...document.documentElement.classList].find((c) => c.startsWith('theme-'));
  if (cls) return cls.slice('theme-'.length);
  return `mode-${isLightTheme() ? 'light' : 'dark'}`;
}

/**
 * Every raw token the editor theme is derived from. The signature is compared
 * before any colour resolution, so a redundant apply (every editor mount calls
 * one) is a handful of custom-property reads and an early return.
 */
const THEME_SIGNATURE_VARS = [
  '--bg-base', '--bg-surface', '--bg-panel',
  '--text-main', '--text-muted', '--text-dim', '--text-faint',
  '--accent', '--accent-2', '--success', '--warning', '--info', '--error',
  '--syntax-comment', '--syntax-keyword', '--syntax-string', '--syntax-number',
  '--syntax-type', '--syntax-function',
  '--sem-parameter', '--sem-property', '--sem-operator', '--sem-function',
  '--sem-method', '--sem-type', '--sem-constant', '--sem-namespace',
  '--sem-decorator', '--sem-macro', '--sem-modifier', '--sem-library',
  '--sem-variable',
  '--border', '--border-strong', '--border-subtle',
] as const;

function themeSignature(): string {
  const mode = isLightTheme() ? 'light' : 'dark';
  const values = readCssVars(THEME_SIGNATURE_VARS);
  return `${appThemeKey()}:${mode}:${THEME_SIGNATURE_VARS.map((name, i) => `${name}=${values[i]}`).join(';')}`;
}

function shortHash(value: string): string {
  let h = 5381;
  for (let i = 0; i < value.length; i++) h = ((h * 33) ^ value.charCodeAt(i)) >>> 0;
  return h.toString(36).padStart(6, '0').slice(0, 6);
}

function resolveTokenVar(vars: string[], fallbackHex?: string): string {
  for (const name of vars) {
    const raw = cssVar(name);
    if (!raw) continue;
    const hex = resolveColor(raw, '');
    if (/^#[0-9a-f]{6}$/i.test(hex)) return hex;
  }
  return fallbackHex !== undefined && /^#[0-9a-f]{6}$/i.test(fallbackHex) ? fallbackHex : neutralHex('fg');
}

// -- Tokenizer rules ---------------------------------------------------------
//
// The colours are not defined here: every Monaco scope is owned by a role in
// the single semantic palette (syntaxPalette.ts), the same table that drives
// chat code blocks. This function only projects that palette into Monaco's
// rule format and appends the semantic-token enhancement layer.

function paletteForTheme(themeKey: string, bgHex: string, surfaceHex: string): SyntaxPalette {
  return buildSyntaxPalette({
    themeKey,
    background: bgHex,
    surface: surfaceHex,
    isDark: !isLightTheme(),
    getToken: (name) => {
      const raw = cssVar(name);
      if (!raw) return undefined;
      const hex = resolveColor(raw, '');
      return /^#[0-9a-f]{6}$/i.test(hex) ? hex : undefined;
    },
  });
}

function tokenRules(
  palette: SyntaxPalette,
  bgHex: string,
  minRatio: number,
): monaco.editor.ITokenThemeRule[] {
  const rules = monacoRulesFromPalette(palette) as monaco.editor.ITokenThemeRule[];
  // Semantic-token colouring is an enhancement on top of the tokenizer rules; a
  // failure in it must never take the theme down with it.
  try {
    rules.push(...semanticTokenRules(bgHex, minRatio));
  } catch {
    /* tokenizer colours only */
  }
  return rules;
}

// -- Semantic-token colour rules ----------------------------------------------
//
// A server's semantic token reaches the theme as
// `getTokenStyleMetadata(type, modifiers)`, i.e. a lookup of the LSP type name
// (`function`, `method`, `enumMember`, …) - not a Monarch token. Every spec type
// therefore needs an explicit rule here, and it needs one pointing at a
// *distinct* colour: pointing it at the same `--syntax-*` token the tokenizer
// rule for that name already uses renders the server's answer invisible, which
// is exactly the "everything is the same colour" symptom. Hence the `--sem-*`
// slots in styles/tokens.css. Monaco merges semantic tokens on top of the
// tokenizer's (they are applied over the line's token array), so a rule here
// takes precedence over the regex guess it shares a name with.

const SEMANTIC_FALLBACK: Record<string, NeutralKey> = {
  namespace: 'accent2', type: 'accent2', class: 'accent2', enum: 'accent2',
  interface: 'accent2', struct: 'accent2', typeParameter: 'accent2',
  enumMember: 'warning', event: 'info', function: 'info', method: 'info',
  macro: 'accent', keyword: 'accent', number: 'warning', string: 'success',
  regexp: 'success', comment: 'muted', modifier: 'muted', decorator: 'warning',
  operator: 'muted', variable: 'fg', property: 'fg', parameter: 'fg',
};

function semanticTokenRules(bgHex: string, minRatio: number): monaco.editor.ITokenThemeRule[] {
  const resolved = new Map<string, string>();
  const rules: monaco.editor.ITokenThemeRule[] = [];

  for (const type of LSP_SEMANTIC_TOKEN_TYPES) {
    const vars = SEMANTIC_TOKEN_THEME_VARS[type];
    if (!vars) continue;
    const fallback = SEMANTIC_FALLBACK[type];
    const base = resolveTokenVar(vars, fallback ? neutralHex(fallback) : undefined);
    const saturate = semanticTokenSaturate(type);
    const foreground = saturate && saturate > 0
      ? vibrantize(base, bgHex, minRatio, saturate)
      : ensureContrast(base, bgHex, minRatio);
    resolved.set(type, foreground);
    // Emitted unconditionally, including for types a Monarch rule also claims
    // (function, variable, parameter, string, keyword, …). Skipping the shared
    // names - as this once did - is what made semantic highlighting a no-op:
    // monaco merges rules by token, so the last one registered for a name is
    // the one `getTokenStyleMetadata` returns, and a server that knows an
    // identifier is a *field* rather than a bare word must be allowed to
    // overrule the regex. More specific Monarch names (`keyword.control`) still
    // win for tokens the server did not classify, because the trie matches the
    // longest rule.
    rules.push({ token: type, foreground });
  }

  // Colours for the modifier rules below, resolved once.
  const libraryFg = ensureContrast(
    resolveTokenVar(['--sem-library'], neutralHex('muted')),
    bgHex,
    minRatio,
  );
  const readonlyFg = ensureContrast(
    resolveTokenVar(['--sem-constant'], neutralHex('warning')),
    bgHex,
    minRatio,
  );
  const staticFg = ensureContrast(
    resolveTokenVar(['--sem-method'], neutralHex('info')),
    bgHex,
    minRatio,
  );

  // A modifier reaches the theme as `<type>.<modifier>`, and the token trie only
  // matches rules written for that exact pair - so each is styled per type. The
  // colour is repeated on every rule because one that sets only a font style
  // would drop the token's foreground to the default text colour.
  for (const [type, foreground] of resolved) {
    rules.push({ token: `${type}.deprecated`, foreground, fontStyle: 'strikethrough' });
    rules.push({ token: `${type}.documentation`, foreground, fontStyle: 'italic' });
    // The definition site of a symbol: bold is what makes "here is where this
    // is defined" readable at a glance without a second look.
    rules.push({ token: `${type}.declaration`, foreground, fontStyle: 'bold' });
    rules.push({ token: `${type}.definition`, foreground, fontStyle: 'bold' });
    // Standard library and other non-first-party code recede so the code being
    // written stays the brightest thing on screen.
    rules.push({ token: `${type}.defaultLibrary`, foreground: libraryFg });
    rules.push({ token: `${type}.readonly`, foreground: readonlyFg });
    rules.push({ token: `${type}.static`, foreground: staticFg });
  }

  return rules;
}

// -- Static base theme -------------------------------------------------------
// Defined synchronously at module init so activeHaruThemeName() always names
// an existing theme (@monaco-editor/react calls setTheme(activeHaruThemeName())
// when creating editors; before this existed the name was undefined and Monaco
// silently fell back to built-in VS light). It prefers the real theme tokens
// and falls back per-value to the document's own neutral ramp only when the
// stylesheet has not settled yet, so it works before CSS lands and in occluded
// windows where rAF/rIC never fire.
function staticModeIsDark(): boolean {
  try {
    const s = useStore.getState();
    if (s.themeMode === 'light') return false;
    if (s.themeMode === 'system') {
      return typeof window !== 'undefined' && typeof window.matchMedia === 'function'
        ? window.matchMedia('(prefers-color-scheme: dark)').matches
        : true;
    }
  } catch {
    /* default below */
  }
  return true;
}

export function defineStaticBaseTheme(): string {
  if (staticThemeDefined) return activeHaruThemeName();
  const dark = staticModeIsDark();
  const minRatio = dark ? 4.0 : 4.5;
  const key = (k: NeutralKey): string => neutralHex(k, dark);
  const bg = resolveTokenVar(['--bg-base'], key('bg'));
  const fg = resolveTokenVar(['--text-main'], key('fg'));
  const accent = resolveTokenVar(['--accent'], key('accent'));
  const warning = resolveTokenVar(['--warning'], key('warning'));
  const surface = resolveTokenVar(['--bg-surface', '--bg-base'], key('bg'));
  const panel = resolveTokenVar(['--bg-panel', '--bg-surface', '--bg-base'], key('bg'));
  const borderStrong = resolveTokenVar(['--border-strong', '--border'], key('muted'));
  const borderSubtle = resolveTokenVar(['--border-subtle', '--border'], key('muted'));
  const textMuted = resolveTokenVar(['--text-muted', '--text-main'], key('muted'));
  const textDim = resolveTokenVar(['--text-dim', '--text-muted', '--text-main'], key('muted'));
  const themeName = `haru-static-${dark ? 'dark' : 'light'}`;
  const palette = paletteForTheme(themeName, bg, surface);
  const rules: monaco.editor.ITokenThemeRule[] = tokenRules(palette, bg, minRatio);
  monaco.editor.defineTheme(themeName, {
    base: dark ? 'vs-dark' : 'vs',
    inherit: true,
    rules,
    colors: {
      'editor.background': bg,
      'editor.foreground': fg,
      'editorLineNumber.foreground': textDim,
      'editorLineNumber.activeForeground': accent,
      'editor.lineHighlightBackground': alpha(surface, 0.6, bg),
      ...editorHighlightColors({ accent, warning, fg, bg }),
      'editorCursor.foreground': accent,
      'editorIndentGuide.background1': borderSubtle,
      'editorIndentGuide.activeBackground1': borderStrong,
      'editorWidget.background': panel,
      'editorWidget.border': borderStrong,
      'editorWidget.hoverBackground': panel,
      'editorSuggestWidget.background': panel,
      'editorSuggestWidget.border': borderStrong,
      'editorSuggestWidget.selectedBackground': alpha(fg, 0.09, panel),
      'editorHoverWidget.background': panel,
      'editorHoverWidget.border': borderStrong,
      'editorHoverWidget.foreground': fg,
      // The hover stacks one block per registered provider; without an explicit
      // separator colour the blocks visually run together.
      'editorHoverWidget.statusBarBackground': surface,
      'hoverWidget.foreground': fg,
      'scrollbarSlider.background': alpha(fg, 0.13, bg),
      'scrollbarSlider.hoverBackground': alpha(fg, 0.22, bg),
      'scrollbarSlider.activeBackground': alpha(fg, 0.3, bg),
      'editorGutter.background': bg,
      // Unset by monaco, the whitespace renderer falls back to a dim default and
      // paints its SVG dot overlay on top of text selections.
      'editorWhitespace.foreground': textDim,
      // Monaco exception: theme colour values are literals by API, not CSS.
      // Fully transparent keeps the whitespace dot overlay off text selections.
      'editorWhitespace.background': '#00000000',
      'minimap.background': bg,
      'minimapSlider.background': alpha(fg, 0.12, bg),
      'minimapSlider.hoverBackground': alpha(fg, 0.22, bg),
      'minimapSlider.activeBackground': alpha(fg, 0.3, bg),
      'breadcrumb.background': surface,
      'breadcrumb.foreground': textMuted,
      'breadcrumb.focusForeground': fg,
      'focusBorder': accent,
      ...overlayColors({
        bg, fg, muted: textMuted, accent, warning, info: key('info'),
        surface, panel, borderStrong, borderSubtle,
      }),
      'editorError.foreground': key('error'),
      'editorWarning.foreground': warning,
      'editorInfo.foreground': key('info'),
    },
  });
  monaco.editor.setTheme(themeName);
  currentThemeName = themeName;
  staticThemeDefined = true;
  return themeName;
}

export function isStaticBaseThemeOnly(): boolean {
  return appliedThemeSignature === null;
}

/**
 * Overlay-surface colours shared by both theme definitions: find widget,
 * suggest/rename/parameter widgets, peek views, the diff editor and the
 * inlay-hint surface. Without them monaco falls back to the vs/vs-dark defaults,
 * which is why find & replace stayed grey-white across all 16 HARU themes.
 */
function overlayColors(p: {
  bg: string; fg: string; muted: string; accent: string; warning: string; info: string;
  surface: string; panel: string; borderStrong: string; borderSubtle: string;
}): Record<string, string> {
  return {
    'editorWidget.background': p.panel,
    'editorWidget.foreground': p.fg,
    'editorWidget.border': p.borderStrong,
    'editorWidget.resizeBorder': p.accent,
    'editorWidget.hoverBackground': p.surface,
    'editorWidget.focusBorder': p.accent,
    'editorWidget.shadow': p.borderSubtle,
    'input.background': p.surface,
    'input.foreground': p.fg,
    'input.border': p.borderStrong,
    'input.placeholderForeground': p.muted,
    'inputOption.activeBackground': alpha(p.accent, EDITOR_HIGHLIGHT_LADDER.selection, p.panel),
    'inputOption.activeBorder': p.accent,
    'inputOption.activeForeground': p.fg,
    'dropdown.background': p.panel,
    'dropdown.listBackground': p.panel,
    // The global Find widget (Ctrl+Shift+F) is a separate surface from the
    // in-editor one and falls back to the vs palette without these.
    'findWidget.background': p.panel,
    'findWidget.foreground': p.fg,
    'findWidget.border': p.borderStrong,
    'findWidget.findMatchBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findActive, p.panel),
    'findWidget.findMatchForeground': p.fg,
    'findWidget.findMatchHighlightBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findMatch, p.panel),
    'findWidget.findMatchHighlightForeground': p.fg,
    'findWidget.replaceMatchBackground': alpha(p.accent, EDITOR_HIGHLIGHT_LADDER.selection, p.panel),
    'findWidget.replaceMatchForeground': p.fg,
    'findWidget.editorFindMatchBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findActive, p.bg),
    'findWidget.editorFindMatchForeground': p.fg,
    'findWidget.editorFindMatchHighlightBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findMatch, p.bg),
    'findWidget.toggleButton.background': alpha(p.fg, 0.07, p.panel),
    'findWidget.toggleButton.foreground': p.muted,
    'findWidget.toggleButton.hoverBackground': alpha(p.fg, 0.13, p.panel),
    'findWidget.toggleButton.hoverForeground': p.fg,
    'editorFindWidget.background': p.panel,
    'editorFindWidget.foreground': p.fg,
    'editorFindWidget.border': p.borderStrong,
    'editorFindWidget.shadow': p.borderSubtle,
    // The Match Case / Whole Word / Regex toggle strip inherits the widget
    // background; without these it paints a light-vs block inside the panel.
    'editorFindWidget.toggleBackground': alpha(p.fg, 0.05, p.panel),
    'editorFindWidget.matchBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findMatch, p.panel),
    'editorFindWidget.matchBorder': p.warning,
    'editorFindWidget.replaceBackground': alpha(p.accent, EDITOR_HIGHLIGHT_LADDER.selection, p.panel),
    'editorFindWidget.replaceBorder': p.accent,
    'editorFindWidgetEditor.background': p.surface,
    'editorFindWidgetEditor.findMatchBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findActive, p.bg),
    'editorFindWidgetEditor.findMatchBorder': p.warning,
    'editorFindWidgetEditor.replaceMatchBackground': alpha(p.accent, EDITOR_HIGHLIGHT_LADDER.selection, p.bg),
    'editorFindWidgetEditor.replaceMatchBorder': p.accent,
    'editorFindWidgetEditor.lookAheadBackground': alpha(p.accent, EDITOR_HIGHLIGHT_LADDER.range, p.bg),
    'editorFindRangeHighlight.background': alpha(p.accent, EDITOR_HIGHLIGHT_LADDER.range, p.bg),
    'editorFindRangeHighlight.border': 'transparent',
    'editorFindMatchBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findActive, p.bg),
    'editorFindMatchBorder': p.warning,
    'editorFindMatchHighlightBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findMatch, p.bg),
    'editorFindMatchHighlightBorder': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findBorder, p.bg),
    'editorFindRangeFindMatchBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findActive, p.bg),
    'editorFindRangeFindMatchBorder': p.warning,
    'editorSuggestWidget.background': p.panel,
    'editorSuggestWidget.foreground': p.fg,
    'editorSuggestWidget.border': p.borderStrong,
    'editorSuggestWidget.selectedBackground': alpha(p.fg, 0.09, p.panel),
    'editorSuggestWidget.selectedForeground': p.fg,
    'editorSuggestWidget.highlightForeground': p.accent,
    'editorSuggestWidget.focusHighlightForeground': p.accent,
    'editorSuggestPreview.background': p.surface,
    'editorSuggestPreview.border': p.borderStrong,
    'editorHoverWidget.background': p.panel,
    'editorHoverWidget.foreground': p.fg,
    'editorHoverWidget.border': p.borderStrong,
    'editorHoverWidget.statusBarBackground': p.surface,
    'peekViewEditor.background': p.surface,
    'peekViewEditor.matchHighlightBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findMatch, p.surface),
    'peekViewEditor.matchHighlightBorder': p.warning,
    'peekViewEditorGutter.background': p.panel,
    'peekViewResult.background': p.panel,
    'peekViewResult.fileForeground': p.fg,
    'peekViewResult.lineForeground': p.muted,
    'peekViewResult.matchHighlightBackground': alpha(p.warning, EDITOR_HIGHLIGHT_LADDER.findMatch, p.panel),
    'peekViewResult.selectionBackground': alpha(p.accent, EDITOR_HIGHLIGHT_LADDER.selection, p.panel),
    'peekViewTitle.background': p.panel,
    'peekViewTitleLabel.foreground': p.fg,
    'peekViewTitleDescription.foreground': p.muted,
    'diffEditor.insertedTextBackground': alpha(p.accent, 0.16, p.bg),
    'diffEditor.removedTextBackground': alpha(p.info, 0.16, p.bg),
    'diffEditor.insertedLineBackground': alpha(p.accent, 0.08, p.bg),
    'diffEditor.removedLineBackground': alpha(p.info, 0.08, p.bg),
    'diffEditorGutter.insertedLineBackground': alpha(p.accent, 0.14, p.bg),
    'diffEditorGutter.removedLineBackground': alpha(p.info, 0.14, p.bg),
    'diffEditorOverview.insertedForeground': p.accent,
    'diffEditorOverview.removedForeground': p.info,
    'inlayHintBackground': alpha(p.bg, 0.72, p.panel),
    'inlayHint.foreground': p.muted,
    'editorInlayHint.background': alpha(p.bg, 0.72, p.panel),
    'editorInlayHint.foreground': p.muted,
    'editorLightBulb.foreground': p.warning,
    'editorLightBulbAutoFix.foreground': p.accent,
    'editorCodeLens.foreground': p.muted,
    'editorLink.activeForeground': p.accent,
    'editorMarkerNavigation.background': p.panel,
  };
}

/**
 * Re-derive the Monaco theme from the live document.
 *
 * Memoised on a raw-token signature: every editor mount calls this, and theme
 * observers fire in bursts, but only a real change may define a new theme and
 * force monaco to repaint. The theme id carries the app theme and a hash of the
 * signature, so going back to a previous theme reuses the definition monaco
 * already has instead of growing an unbounded `haru-vN` list.
 */
export function applyHaruTheme() {
  const signature = themeSignature();
  if (signature === appliedThemeSignature) return;
  const dark = !isLightTheme();
  const themeName = `haru-${appThemeKey()}-${shortHash(signature)}`;
  clearResolvedColorCache();
  const bg = resolveTokenVar(['--bg-base'], neutralHex('bg'));
  const fg = resolveTokenVar(['--text-main'], neutralHex('fg'));
  const accent = resolveTokenVar(['--accent'], neutralHex('accent'));
  const warning = resolveTokenVar(['--warning'], neutralHex('warning'));
  const surface = resolveTokenVar(['--bg-surface', '--bg-base'], neutralHex('bg'));
  const panel = resolveTokenVar(['--bg-panel', '--bg-surface', '--bg-base'], neutralHex('bg'));
  const borderStrong = resolveTokenVar(['--border-strong', '--border'], neutralHex('muted'));
  const borderSubtle = resolveTokenVar(['--border-subtle', '--border'], neutralHex('muted'));
  const textMuted = resolveTokenVar(['--text-muted', '--text-main'], neutralHex('muted'));
  const textDim = resolveTokenVar(['--text-dim', '--text-muted', '--text-main'], neutralHex('muted'));
  const palette = paletteForTheme(signature, bg, surface);

  monaco.editor.defineTheme(themeName, {
    base: dark ? 'vs-dark' : 'vs',
    inherit: true,
    rules: tokenRules(palette, bg, dark ? 4.0 : 4.5),
    colors: {
      'editor.background': bg,
      'editor.foreground': fg,
      'editorLineNumber.foreground': textDim,
      'editorLineNumber.activeForeground': accent,
      'editor.lineHighlightBackground': alpha(surface, 0.6, bg),
      ...editorHighlightColors({ accent, warning, fg, bg }),
      'editorCursor.foreground': accent,
      'editorIndentGuide.background1': borderSubtle,
      'editorIndentGuide.activeBackground1': borderStrong,
      'editorWidget.background': panel,
      'editorWidget.border': borderStrong,
      'editorWidget.hoverBackground': panel,
      'editorSuggestWidget.background': panel,
      'editorSuggestWidget.border': borderStrong,
      'editorSuggestWidget.selectedBackground': alpha(fg, 0.09, panel),
      'editorHoverWidget.background': panel,
      'editorHoverWidget.border': borderStrong,
      'editorHoverWidget.foreground': fg,
      // The hover stacks one block per registered provider; without an explicit
      // separator colour the blocks visually run together.
      'editorHoverWidget.statusBarBackground': surface,
      'hoverWidget.foreground': fg,
      'scrollbarSlider.background': alpha(fg, 0.13, bg),
      'scrollbarSlider.hoverBackground': alpha(fg, 0.22, bg),
      'scrollbarSlider.activeBackground': alpha(fg, 0.3, bg),
      'editorGutter.background': bg,
      // Unset by monaco, the whitespace renderer falls back to a dim default and
      // paints its SVG dot overlay on top of text selections.
      'editorWhitespace.foreground': textDim,
      // Monaco exception: theme colour values are literals by API, not CSS.
      // Fully transparent keeps the whitespace dot overlay off text selections.
      'editorWhitespace.background': '#00000000',
      'minimap.background': bg,
      'minimapSlider.background': alpha(fg, 0.12, bg),
      'minimapSlider.hoverBackground': alpha(fg, 0.22, bg),
      'minimapSlider.activeBackground': alpha(fg, 0.3, bg),
      'breadcrumb.background': surface,
      'breadcrumb.foreground': textMuted,
      'breadcrumb.focusForeground': fg,
      'focusBorder': accent,
      ...overlayColors({
        bg, fg, muted: textMuted, accent, warning,
        info: resolveTokenVar(['--info'], neutralHex('info')),
        surface, panel, borderStrong, borderSubtle,
      }),
      'editorError.foreground': resolveTokenVar(['--error'], neutralHex('error')),
      'editorWarning.foreground': resolveTokenVar(['--warning'], neutralHex('warning')),
      'editorInfo.foreground': resolveTokenVar(['--info'], neutralHex('info')),
    },
  });
  monaco.editor.setTheme(themeName);
  currentThemeName = themeName;
  appliedThemeSignature = signature;
  // Publish the same palette to the chat CSS layer (syntax.css reads --syn-*).
  // The chat observer in packages without a Monaco editor writes identical
  // values; the memo in syntaxPalette makes the second writer a no-op.
  if (typeof document !== 'undefined') {
    for (const [name, value] of Object.entries(palette.cssVars)) {
      document.documentElement.style.setProperty(name, value);
    }
  }
}

export function scheduleApplyHaruTheme(force = false): void {
  if (typeof requestAnimationFrame === 'undefined') {
    applyHaruTheme();
    return;
  }
  requestAnimationFrame(() => {
    // Cache clear + re-apply so CSS vars are re-read from the fully-loaded
    // stylesheet. A throw here (teardown race, occluded window throttling)
    // must not wedge the editor on the static base forever - retry once.
    const runRefinedApply = () => {
      clearResolvedColorCache();
      applyHaruTheme();
    };
    const idleApply = () => {
      try {
        runRefinedApply();
      } catch {
        setTimeout(() => {
          try {
            runRefinedApply();
          } catch {
            /* keep static base */
          }
        }, 100);
      }
    };
    if (typeof requestIdleCallback !== 'undefined') {
      requestIdleCallback(idleApply, { timeout: 50 });
    } else {
      idleApply();
    }
  });
  void force; // suppress unused-param lint warning
}

// Module-init bootstrap: guarantees activeHaruThemeName() is a defined theme
// before any editor instance exists. Must run after the color tables and
// token rules above are initialized. Worst case (throw) leaves the name empty,
// and activeHaruThemeName() reports the static default.
try {
  defineStaticBaseTheme();
} catch {
  /* keep going without the static base */
}

let themeInit = false;
let themeWatchInstalled = false;
let themeRefreshTimer: ReturnType<typeof setTimeout> | null = null;

const THEME_SLICE_KEYS = [
  'theme',
  'themeMode',
  'darkThemeId',
  'lightThemeId',
  'customDarkTheme',
  'customLightTheme',
] as const;

export function ensureMonacoTheme() {
  if (!themeInit) {
    themeInit = true;
    // Apply synchronously first. requestAnimationFrame and requestIdleCallback
    // are throttled to zero in an occluded or unfocused Tauri window, so
    // deferring the only path to the CSS-var palette left the editor on the
    // static base theme indefinitely. The rAF pass below is now only a refine.
    try {
      applyHaruTheme();
    } catch {
      /* static base is already defined */
    }
    scheduleApplyHaruTheme(false);
    useLspStore.subscribe((s, prev) => {
      if (s.diagnostics !== prev.diagnostics) {
        refreshMarkers(s.diagnostics);
      }
    });
  }
  if (!themeWatchInstalled) {
    themeWatchInstalled = true;
    useStore.subscribe((s, prev) => {
      if (!THEME_SLICE_KEYS.some((key) => s[key] !== prev[key])) return;
      if (themeRefreshTimer) clearTimeout(themeRefreshTimer);
      themeRefreshTimer = setTimeout(() => {
        themeRefreshTimer = null;
        applyHaruTheme();
      }, 150);
    });
  }
}

// -- Diagnostics ? Monaco markers --------------------------------------------

function isFileModel(model: monaco.editor.ITextModel): boolean {
  return model.uri.scheme === 'file';
}

/** URIs that had markers last time refreshMarkers ran (for stale cleanup). */
let prevMarkerUris: Set<string> | null = null;

type MarkerDiag = {
  range: { start: { line: number; character: number }; end: { line: number; character: number } };
  severity?: number;
  message: string;
  source?: string;
  code?: string | number;
};

function refreshMarkers(diags: Map<string, LspDiagnostic[]>) {
  // Cleanup pass: uris that previously had haru-lsp markers but are gone from
  // the diagnostics map must have their markers cleared, otherwise squiggles
  // linger forever after the server publishes an empty publishDiagnostics.
  if (prevMarkerUris) {
    for (const uri of prevMarkerUris) {
      if (diags.has(uri)) continue;
      const model = monaco.editor.getModel(monaco.Uri.parse(uri));
      if (!model || model.isDisposed()) continue;
      monaco.editor.setModelMarkers(model, 'haru-lsp', []);
    }
  }
  prevMarkerUris = new Set(diags.keys());
  for (const [uri, list] of diags) {
    const model = monaco.editor.getModel(monaco.Uri.parse(uri));
    if (!model) continue;
    monaco.editor.setModelMarkers(
      model,
      'haru-lsp',
      list.map((d) => ({
        severity: d.severity === 1 ? monaco.MarkerSeverity.Error : d.severity === 2 ? monaco.MarkerSeverity.Warning : d.severity === 3 ? monaco.MarkerSeverity.Info : monaco.MarkerSeverity.Hint,
        message: d.message,
        source: d.source,
        startLineNumber: d.range.start.line + 1,
        startColumn: d.range.start.character + 1,
        endLineNumber: d.range.end.line + 1,
        endColumn: d.range.end.character + 1,
      })),
    );
  }
}

// -- LSP providers (registered once per language id) -------------------------

const registered = new Set<string>();
/** Providers registered through {@link registerOptional}, dropped on a project
 *  switch: `resetProviderRegistry` clears the `registered` guard, so without
 *  this a re-registered language would answer every request twice. */
const optionalProviders: monaco.IDisposable[] = [];

export function resetProviderRegistry(): void {
  registered.clear();
  knownLanguageIds = null;
  for (const d of optionalProviders.splice(0)) {
    try {
      d.dispose();
    } catch {
      /* already disposed with its editor */
    }
  }
}
const extToLangId: Record<string, string> = {
  ts: 'typescript', tsx: 'typescript',
  js: 'javascript', jsx: 'javascript', mjs: 'javascript', cjs: 'javascript',
  css: 'css', scss: 'scss', less: 'less',
  html: 'html', htm: 'html', vue: 'html', svelte: 'html',
  json: 'json', jsonc: 'json',
  rs: 'rust', py: 'python', sql: 'sql',
  yaml: 'yaml', yml: 'yaml',
  md: 'markdown', mdx: 'mdx',
  sh: 'shell', bash: 'shell', zsh: 'shell',
  go: 'go', java: 'java',
  c: 'c', h: 'c',
  cpp: 'cpp', hpp: 'cpp', cc: 'cpp', cxx: 'cpp',
  cs: 'csharp',
  kt: 'kotlin', kts: 'kotlin',
  dart: 'dart', php: 'php', rb: 'ruby',
  lua: 'lua', xml: 'xml', toml: 'toml',
  ini: 'ini', cfg: 'ini', conf: 'ini',
  bat: 'bat', cmd: 'bat', ps1: 'powershell', psm1: 'powershell', psd1: 'powershell',
  gql: 'graphql', graphql: 'graphql',
  proto: 'protobuf',
  ex: 'elixir', exs: 'elixir',
  swift: 'swift', scala: 'scala',
  r: 'r', clj: 'clojure', cljs: 'clojure', cljc: 'clojure',
  dockerfile: 'dockerfile',
  gradle: 'groovy', groovy: 'groovy', gvy: 'groovy',
  // bundled basic languages not covered above
  fs: 'fsharp', fsx: 'fsharp', fsi: 'fsharp',
  tf: 'hcl', tfvars: 'hcl', hcl: 'hcl',
  hbs: 'handlebars', handlebars: 'handlebars',
  cshtml: 'razor', razor: 'razor',
  sol: 'solidity', solidity: 'solidity',
  cls: 'apex', apex: 'apex',
  abap: 'abap',
  coffee: 'coffee', litcoffee: 'coffee',
  jl: 'julia', julia: 'julia',
  scm: 'scheme', scheme: 'scheme',
  tcl: 'tcl',
  pas: 'pascal', pp: 'pascal', pascal: 'pascal',
  m: 'objective-c', mm: 'objective-c',
  rst: 'restructuredtext',
  wgsl: 'wgsl',
  vue_: 'html',
  st: 'st', smalltalk: 'st',
  sb3: 'sb',
  qs: 'qsharp',
  cypher: 'cypher',
  // wordlist-registered languages (extraLanguages.ts)
  f90: 'fortran', f95: 'fortran', f03: 'fortran', f08: 'fortran', f: 'fortran', for: 'fortran',
  asm: 'assembly', inc: 'assembly',
  adb: 'ada', ads: 'ada',
  sas: 'sas',
  ml: 'ocaml', mli: 'ocaml',
  pro: 'prolog', plg: 'prolog', prolog: 'prolog',
  zig: 'zig',
  vbs: 'vbscript',
  d: 'd',
  hs: 'haskell', lhs: 'haskell',
  erl: 'erlang', hrl: 'erlang',
  v: 'verilog', vh: 'verilog',
  vhd: 'vhdl', vhdl: 'vhdl',
  nix: 'nix',
  cmake: 'cmake',
  feature: 'gherkin',
  j2: 'jinja2', jinja: 'jinja2', jinja2: 'jinja2',
  cu: 'cuda', cuh: 'cuda',
  glsl: 'glsl', vert: 'glsl', frag: 'glsl', geom: 'glsl', comp: 'glsl', tesc: 'glsl', tese: 'glsl',
  hlsl: 'hlsl', fx: 'hlsl', fxh: 'hlsl', hlsli: 'hlsl',
  as: 'actionscript',
  awk: 'awk',
  lisp: 'commonlisp', cl: 'commonlisp', lsp: 'commonlisp',
  xsl: 'xml', xslt: 'xml',
};

const filenameToLangId: Record<string, string> = {
  dockerfile: 'dockerfile',
  '.env': 'ini',
  '.editorconfig': 'ini',
  makefile: 'plaintext',
  gnumakefile: 'plaintext',
  license: 'plaintext',
  '.gitignore': 'plaintext',
  'build.gradle': 'groovy',
  'settings.gradle': 'groovy',
  'gradle.properties': 'ini',
  'pom.xml': 'xml',
  'package.json': 'json',
  'tsconfig.json': 'json',
  'pyproject.toml': 'toml',
  'cargo.toml': 'toml',
  'go.mod': 'plaintext',
  'go.sum': 'plaintext',
  'cmakelists.txt': 'cmake',
  'cmakecache.txt': 'cmake',
  '.npmrc': 'ini',
  '.prettierrc': 'json',
  '.eslintrc': 'json',
  'gulpfile.js': 'javascript',
  'gruntfile.js': 'javascript',
};

let knownLanguageIds: Set<string> | null = null;

function getKnownLanguageIds(): Set<string> {
  if (!knownLanguageIds) {
    try {
      knownLanguageIds = new Set(monaco.languages.getLanguages().map((l) => l.id));
    } catch {
      knownLanguageIds = new Set();
    }
  }
  return knownLanguageIds;
}

function safeLanguageId(id: string): string {
  return id && getKnownLanguageIds().has(id) ? id : 'plaintext';
}

export function languageIdFor(name: string): string {
  const base = (name.split(/[\\/]/).pop() ?? name).toLowerCase();
  if (base in filenameToLangId) return safeLanguageId(filenameToLangId[base]);
  const m = /\.([A-Za-z0-9]+)$/.exec(base);
  const ext = m ? m[1] : '';
  // HARU's own table answers first, even when an extension also claims the
  // extension: decision 6 in `docs/EXTENSIONS.md` - extensions add, they do not
  // take over. A mapping an extension contributed for an extension HARU already
  // routes is therefore never even written (see `registerExtensionLanguage`).
  if (ext in extToLangId) return safeLanguageId(extToLangId[ext]);
  const contributed = extensionExtToLangId.get(ext);
  if (contributed) return safeLanguageId(contributed);
  return safeLanguageId(ext || 'plaintext');
}

// -- Extension-contributed languages ------------------------------------------
//
// Extensions add languages through `defineWordlistLanguage` — the same function
// `extraLanguages.ts` uses — so there is one registration path, one set of
// Monarch defaults, and one idempotence guard, rather than a parallel mechanism
// that drifts from the built-ins. Two consequences are load-bearing:
//
//   * An id that is already registered is left alone. That guard is the
//     built-in's protection: monaco's own bundle and `extraLanguages.ts` own
//     `rust`, `zig`, `toml` and the rest, and an extension asking for one of
//     those ids keeps HARU's grammar instead of overwriting it with an empty
//     wordlist. The caller is handed `'taken'` so the collision can be reported
//     rather than happening silently.
//   * Registering the id is only half the job. HARU routes file extensions by
//     hand through `extToLangId`, so a language nothing routes to is never
//     reached by a file, and the contribution would do nothing at all.

/** Whether an id was free, or something already owned it. */
export type ExtensionLanguageOutcome = 'registered' | 'taken';

/** `contributes.languages[]`, narrowed to what registration needs. */
export interface ExtensionLanguageSpec {
  id: string;
  extensions?: readonly string[];
  aliases?: readonly string[];
}

/** Ids registered from a manifest, and the file extensions routed to them. */
const extensionLanguages = new Map<string, string[]>();
const extensionExtToLangId = new Map<string, string>();

/**
 * Register HARU's own languages: TOML plus the top-100 wordlist Monarch set.
 *
 * Idempotent, and safe to call before this module's body has finished
 * evaluating — which is exactly when an extension sync can arrive.
 */
export function ensureBuiltinLanguages(): void {
  if (builtinsRegistered) return;
  builtinsRegistered = true;
  registerTomlLanguage();
  registerExtraLanguages();
}

/** `.rs`, `rs` and `.RS` are the same file extension to monaco's registry. */
function normalizeLanguageExtensions(raw: readonly string[] | undefined): string[] {
  const bare: string[] = [];
  for (const ext of raw ?? []) {
    const cleaned = ext.trim().toLowerCase().replace(/^\.+/, '');
    if (cleaned && !bare.includes(cleaned)) bare.push(cleaned);
  }
  return bare.map((ext) => `.${ext}`);
}

/**
 * Register one extension-contributed language.
 *
 * `extensions` are written with a leading dot in a manifest and stored bare in
 * `extToLangId`, so they are normalised once here — the same normalisation
 * `LspServerContribution::to_config` does on the Rust side.
 *
 * Aliases and file extensions are only honoured for a language this call
 * actually added. A `'taken'` id already has an owner with its own aliases and
 * extensions, and re-routing its files to a different id would be an extension
 * taking over a built-in, which is the one thing decision 6 forbids.
 *
 * Applies from the next `languageIdFor` call onwards. A tab already open on a
 * file whose extension was unknown a moment ago keeps the language it was created
 * with until it is reopened — `MonacoEditor` memoises the id per file name, and
 * invalidating that would mean remounting every open editor.
 */
export function registerExtensionLanguage(
  language: ExtensionLanguageSpec,
): ExtensionLanguageOutcome {
  // Built-ins first: an extension must not be able to claim an id HARU is about
  // to register itself.
  ensureBuiltinLanguages();
  const id = language.id.trim();
  if (!id) return 'taken';

  const extensions = normalizeLanguageExtensions(language.extensions);
  const taken = getKnownLanguageIds().has(id);
  defineWordlistLanguage({
    id,
    extensions,
    aliases: language.aliases ? [...language.aliases] : undefined,
  });
  if (taken) return 'taken';

  // The id cache was built before the register above, so `safeLanguageId` would
  // still answer 'plaintext' for the id that was just added.
  knownLanguageIds = null;
  extensionLanguages.set(id, extensions);
  for (const ext of extensions) {
    const bare = ext.slice(1);
    // Only where HARU's own table is silent. `languageIdFor` checks that table
    // first, so a mapping written here for an extension HARU already routes
    // would be dead code that reads as "this extension took the file".
    if (bare in extToLangId) continue;
    extensionExtToLangId.set(bare, id);
  }
  return 'registered';
}

/**
 * Withdraw every extension-contributed language whose id is not in `activeIds`.
 *
 * Monaco cannot unregister a language: `monaco.languages.register` is one-way
 * and the API has no counterpart. What is withdrawn is HARU's half of the deal
 * — the file extensions stop routing to the language, so disabling an extension
 * takes effect on the next file open with no window reload. The id itself stays
 * known to monaco until HARU restarts, and that is the one part of it that
 * needs a reload.
 *
 * `knownLanguageIds` is dropped for the same reason `registerExtensionLanguage`
 * drops it: the cache was taken while the withdrawn id was still a valid answer.
 */
export function pruneExtensionLanguages(activeIds: ReadonlySet<string>): string[] {
  const withdrawn: string[] = [];
  for (const id of [...extensionLanguages.keys()]) {
    if (activeIds.has(id)) continue;
    extensionLanguages.delete(id);
    for (const [ext, languageId] of [...extensionExtToLangId]) {
      if (languageId === id) extensionExtToLangId.delete(ext);
    }
    withdrawn.push(id);
  }
  if (withdrawn.length > 0) knownLanguageIds = null;
  return withdrawn;
}

/** Language ids an enabled extension has registered. For diagnostics and tests. */
export function registeredExtensionLanguages(): string[] {
  return [...extensionLanguages.keys()];
}

// -- Editor construction options ----------------------------------------------
// Single source of truth for what `monaco.editor.create` is handed. The editor
// component calls it (and re-calls it whenever a setting changes) so a
// settings toggle and the rendered editor can never drift apart.

export interface HaruEditorOptionsInput {
  settings: EditorSettingsSnapshot;
  readOnly: boolean;
  reducedMotion: boolean;
  /** Blame dots + breakpoint dots share the glyph margin. */
  glyphMargin: boolean;
  /**
   * The attached model is big enough that the expensive decorations are a
   * cost without a payoff (see LARGE_FILE_LINE_THRESHOLD). Optional so the
   * diff editor and tests keep the normal set.
   */
  largeFile?: boolean;
}

/** Past this many lines the editor drops decoration work, not correctness. */
export const LARGE_FILE_LINE_THRESHOLD = 10_000;
/** …or past this many characters (a minified bundle is few lines, huge text). */
export const LARGE_FILE_CHAR_THRESHOLD = 1_000_000;
/**
 * Whether an attached model is past the point where the expensive editor
 * features cost more than they are worth.
 *
 * One boundary, exported so the surface and {@link buildEditorOptions} cannot
 * disagree about it - and testable at the edge: exactly at the threshold is
 * still a normal file, one over is large.
 */
export function isLargeFile(lineCount: number, contentLength: number): boolean {
  return lineCount > LARGE_FILE_LINE_THRESHOLD || contentLength > LARGE_FILE_CHAR_THRESHOLD;
}
/** Monaco's own default; kept explicit because it is now a policy of ours. */
export const MAX_TOKENIZATION_LINE_LENGTH = 20_000;
/** Large models tokenize shorter lines; colouring a generated line is not worth a stall. */
export const LARGE_FILE_MAX_TOKENIZATION_LINE_LENGTH = 5_000;

export function buildEditorOptions({
  settings,
  readOnly,
  reducedMotion,
  glyphMargin,
  largeFile = false,
}: HaruEditorOptionsInput): monaco.editor.IStandaloneEditorConstructionOptions {
  const zoom = Number.isFinite(settings.editorZoom) ? settings.editorZoom : 1;
  const fontSize = Math.max(6, Math.round(settings.fontSize * zoom));
  const lineHeight = Math.max(fontSize + 2, Math.round(settings.lineHeight * zoom));
  return {
    readOnly,
    minimap: {
      // A minimap re-renders the whole model as a second view on every edit;
      // on a large file that is the most expensive decoration of all.
      enabled: settings.minimap && !largeFile,
      renderCharacters: false,
      // Tracks the wrap column. At a fixed 90 anything longer was drawn as one
      // flat slab, which is what made long lines look like they were running
      // underneath the minimap rather than past it.
      maxColumn: settings.wordWrapColumn,
      scale: 2,
      showSlider: 'mouseover',
    },
    fontFamily: editorFontStack(settings.fontFamily),
    fontSize,
    lineHeight,
    tabSize: settings.tabSize,
    insertSpaces: true,
    detectIndentation: false,
    wordWrap: settings.wordWrap,
    // Only meaningful while wordWrap is 'on'/'bounded', which is why it is inert
    // with wrapping off rather than being conditionally omitted. Without it
    // monaco picks its own column, and on an ultrawide a "wrapped" line runs to
    // the far edge of the monitor.
    wordWrapColumn: settings.wordWrapColumn,
    // 'indent' keeps continuations aligned under the opening construct, so a
    // wrapped call is still readable as a block instead of restarting at column
    // zero. monaco's default is 'same'.
    wrappingIndent: 'indent',
    renderWhitespace: settings.renderWhitespace,
    // 'off' is a valid IEditorOptions value (monaco.d.ts:4154) and drops the
    // per-line <svg> whitespace overlay entirely - it otherwise draws dots
    // above the selection layer.
    experimentalWhitespaceRendering: 'off',
    // A line longer than this is left as one plain token: tokenizing a
    // generated/minified line costs far more than the colour is worth.
    maxTokenizationLineLength: largeFile
      ? LARGE_FILE_MAX_TOKENIZATION_LINE_LENGTH
      : MAX_TOKENIZATION_LINE_LENGTH,
    // Semantic tokens are asked for in the background and merged over the
    // tokenizer's answer; they are an enhancement, never a gate on paint - which
    // is why they stay on even for a large file (see LARGE_FILE_* above: the
    // expensive decorations are the synchronous ones).
    'semanticHighlighting.enabled': true,
    // Word-based suggestions scan every open document of the language on each
    // keystroke - off for a large file, where the LSP is the useful source.
    wordBasedSuggestions: largeFile ? 'off' : 'currentDocument',
    bracketPairColorization: { enabled: !largeFile },
    guides: {
      bracketPairs: largeFile ? false : settings.bracketGuides === 'none' ? false : 'active',
      highlightActiveBracketPair: !largeFile && settings.bracketGuides !== 'none',
      highlightActiveIndentation: !largeFile && settings.bracketGuides !== 'none',
      indentation: !largeFile,
    },
    glyphMargin,
    colorDecorators: !largeFile,
    matchBrackets: largeFile ? 'near' : 'always',
    smoothScrolling: true,
    cursorSmoothCaretAnimation: reducedMotion ? 'off' : 'on',
    padding: { top: 12, bottom: 12 },
    scrollBeyondLastLine: false,
    // No dimension is ever passed to layout(): monaco would use it verbatim and
    // a stale value desyncs the gutter from the content layer.
    automaticLayout: true,
    stickyScroll: { enabled: settings.stickyScroll && !largeFile },
    suggest: { preview: !largeFile, showStatusBar: true },
    parameterHints: { enabled: !largeFile },
    links: true,
    linkedEditing: !largeFile,
    inlayHints: { enabled: !largeFile && settings.inlayHints ? 'on' : 'off' },
    folding: !largeFile,
    // Off by default in monaco, so a provider alone would never draw anything.
    // The lens itself is index-derived and resolves off the typing path.
    codeLens: !largeFile,
      // Occurrences repaint every match of the word under the caret across
      // the file (and in the minimap) — the layer behind the saturated-block
      // screenshot on big files. Off past the large-file threshold; below it
      // the ladder's 11% occurrence rung keeps it a whisper, not a slab.
      occurrencesHighlight: largeFile ? 'off' : 'singleFile',
    unicodeHighlight: { ambiguousCharacters: false, invisibleCharacters: false },
    scrollbar: {
      verticalScrollbarSize: 10,
      horizontalScrollbarSize: 10,
      useShadows: false,
    },
    find: {
      addExtraSpaceOnTop: false,
      seedSearchStringFromSelection: 'selection',
    },
    // Alt+Click multi-cursor, Alt+Shift+drag column selection, and the
    // Ctrl+D / Ctrl+Shift+L selection actions below.
    multiCursorModifier: 'alt',
    columnSelection: true,
    multiCursorMergeOverlapping: true,
    // Clicking a line number selects the whole line (Monaco core's LineSelect
    // dispatch), which the selected-line decoration then paints edge to edge.
    // Explicit rather than inherited: this option gates that dispatch, and a
    // core default change must not silently turn gutter clicks back into
    // caret moves.
    selectOnLineNumbers: true,
    contextmenu: false,
  };
}

type LspRangeLike = {
  start: { line: number; character: number };
  end: { line: number; character: number };
};

function toRange(loc: { range: LspRangeLike }): monaco.IRange {
  return {
    startLineNumber: loc.range.start.line + 1,
    startColumn: loc.range.start.character + 1,
    endLineNumber: loc.range.end.line + 1,
    endColumn: loc.range.end.character + 1,
  };
}

const kindMap: Record<number, monaco.languages.CompletionItemKind> = {
  1: monaco.languages.CompletionItemKind.Text,
  2: monaco.languages.CompletionItemKind.Method,
  3: monaco.languages.CompletionItemKind.Function,
  4: monaco.languages.CompletionItemKind.Constructor,
  5: monaco.languages.CompletionItemKind.Field,
  6: monaco.languages.CompletionItemKind.Variable,
  7: monaco.languages.CompletionItemKind.Class,
  8: monaco.languages.CompletionItemKind.Interface,
  9: monaco.languages.CompletionItemKind.Module,
  10: monaco.languages.CompletionItemKind.Property,
  11: monaco.languages.CompletionItemKind.Unit,
  12: monaco.languages.CompletionItemKind.Value,
  13: monaco.languages.CompletionItemKind.Enum,
  14: monaco.languages.CompletionItemKind.Keyword,
  15: monaco.languages.CompletionItemKind.Snippet,
  17: monaco.languages.CompletionItemKind.File,
  18: monaco.languages.CompletionItemKind.Reference,
  21: monaco.languages.CompletionItemKind.Constant,
  22: monaco.languages.CompletionItemKind.Struct,
};

/**
 * A range the SERVER computed, validated and converted to monaco axes.
 *
 * `null` for anything malformed - a server's JSON is untrusted input, and a
 * half-formed range would place the insert somewhere the user is not looking.
 * Two shapes are legal in LSP: `{start, end}`, and a bare Position (the
 * `InsertReplaceEdit` form, which replaces nothing).
 */
function serverRange(raw: unknown): monaco.IRange | null {
  if (!raw || typeof raw !== 'object') return null;
  const pair = field(raw, 'start');
  const start = pair ?? raw;
  const end = field(raw, 'end') ?? start;
  const sLine = asNumber(field(start, 'line'));
  const sChar = asNumber(field(start, 'character'));
  const eLine = asNumber(field(end, 'line'));
  const eChar = asNumber(field(end, 'character'));
  if (sLine === undefined || sChar === undefined || eLine === undefined || eChar === undefined) return null;
  if (sLine < 0 || eLine < 0 || sChar < 0 || eChar < 0) return null;
  return {
    startLineNumber: sLine + 1,
    startColumn: sChar + 1,
    endLineNumber: eLine + 1,
    endColumn: eChar + 1,
  };
}

/**
 * `additionalTextEdits` ? monaco edits. These are the edits a completion item
 * needs BEYOND the insert: an auto-import suggestion arrives as one item whose
 * additional edit adds the `import` line, and dropping it inserts a symbol the
 * file cannot compile.
 */
function serverAdditionalEdits(raw: unknown): monaco.editor.ISingleEditOperation[] {
  if (!Array.isArray(raw)) return [];
  const out: monaco.editor.ISingleEditOperation[] = [];
  for (const edit of raw) {
    const range = serverRange(field(edit, 'range'));
    const text = asString(field(edit, 'newText', 'new_text'));
    if (!range || text === undefined) continue;
    out.push({ range, text });
  }
  return out;
}

interface LspCompletionItem {
  label: string;
  kind?: number;
  detail?: string;
  documentation?: unknown;
  data?: unknown;
  insert_text?: string;
  /**
   * The server's own edit, which carries both the replacement text and the
   * range it wants replaced. Mirrors `zed_lsp::CompletionTextEdit`; the range
   * is `unknown` because LSP allows a bare range or an `insert`/`replace` pair
   * and `serverRange()` validates the shape before it is trusted.
   */
  text_edit?: { new_text?: string; range?: unknown };
  additional_text_edits?: unknown[];
  sort_text?: string;
  filter_text?: string;
  insert_text_format?: number;
  preselect?: boolean;
}

// -- Generic field access (backend proxy may emit camelCase or snake_case) --

function field(obj: unknown, ...keys: string[]): unknown {
  if (typeof obj !== 'object' || obj === null) return undefined;
  const rec = obj as Record<string, unknown>;
  for (const k of keys) {
    const v = rec[k];
    if (v !== undefined && v !== null) return v;
  }
  return undefined;
}

function asNumber(v: unknown): number | undefined {
  return typeof v === 'number' ? v : undefined;
}

function asString(v: unknown): string | undefined {
  return typeof v === 'string' ? v : undefined;
}

/** MarkupContent {value} ? plain/markdown string, plain strings pass through. */
function docText(v: unknown): string | undefined {
  if (typeof v === 'string') return v;
  if (typeof v === 'object' && v !== null) {
    const inner = field(v, 'value');
    if (typeof inner === 'string') return inner;
  }
  return undefined;
}

/**
 * LSP `documentation` is `string | MarkupContent`. Monaco accepts a string or
 * an `IMarkdownString`, but an object passed through verbatim renders nothing.
 * Unwrap the value and keep markdown marked as markdown.
 */
function completionDocumentation(
  v: unknown,
): string | monaco.IMarkdownString | undefined {
  const text = docText(v);
  if (text === undefined) return undefined;
  const kind = typeof v === 'object' && v !== null ? field(v, 'kind') : undefined;
  return kind === 'markdown' ? { value: text } : text;
}

/** Marker-shaped diagnostics ? monaco IMarkerData[] (for CodeAction.diagnostics). */
function markerDataFromDiags(diags: unknown): monaco.editor.IMarkerData[] {
  if (!Array.isArray(diags)) return [];
  const out: monaco.editor.IMarkerData[] = [];
  for (const d of diags as MarkerDiag[]) {
    if (!d || typeof d !== 'object' || !d.range?.start || !d.range.end) continue;
    out.push({
      severity:
        d.severity === 1
          ? monaco.MarkerSeverity.Error
          : d.severity === 2
            ? monaco.MarkerSeverity.Warning
            : d.severity === 3
              ? monaco.MarkerSeverity.Info
              : monaco.MarkerSeverity.Hint,
      message: typeof d.message === 'string' ? d.message : '',
      source: asString(d.source),
      startLineNumber: d.range.start.line + 1,
      startColumn: d.range.start.character + 1,
      endLineNumber: d.range.end.line + 1,
      endColumn: d.range.end.character + 1,
    });
  }
  return out;
}

/** quickfix/refactor/source families pass through verbatim; others dropped. */
function normalizeCodeActionKind(kind: unknown): string | undefined {
  const k = asString(kind);
  if (!k) return undefined;
  for (const family of ['quickfix', 'refactor', 'source'] as const) {
    if (k === family || k.startsWith(`${family}.`)) return k;
  }
  return undefined;
}

/**
 * LSP snippet placeholders (`${1:name}`, `$0`) as they arrive from a server
 * because the client advertises `snippetSupport`. Inserted verbatim they land
 * in the file as literal `${1:name}` text; monaco only expands them when the
 * item is marked as a snippet. The backend's completion DTO carries no
 * `insertTextFormat`, so the grammar itself is the only signal.
 */
const SNIPPET_PLACEHOLDER = /\$\{?\d+[}:]/;

function insertTextRule(text: string): monaco.languages.CompletionItemInsertTextRule {
  return SNIPPET_PLACEHOLDER.test(text)
    ? monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet
    : monaco.languages.CompletionItemInsertTextRule.None;
}

interface LspSignatureInfoRaw {
  label?: unknown;
  documentation?: unknown;
  parameters?: unknown[];
  activeParameter?: unknown;
  active_parameter?: unknown;
}

/**
 * LSP SignatureHelp ? monaco.languages.SignatureHelp.
 * Parameter label offsets are UTF-16 char offsets into signature.label —
 * passed through untouched. No position conversion involved.
 */
function signatureHelpFromLsp(res: unknown): monaco.languages.SignatureHelp | null {
  const rawSignatures = field(res, 'signatures');
  if (!Array.isArray(rawSignatures)) return null;
  const signatures: monaco.languages.SignatureInformation[] = [];
  for (const sig of rawSignatures as LspSignatureInfoRaw[]) {
    const label = asString(field(sig, 'label'));
    if (label === undefined) continue;
    const info: monaco.languages.SignatureInformation = { label, parameters: [] };
    const doc = docText(field(sig, 'documentation'));
    if (doc) info.documentation = doc;
    if (Array.isArray(sig.parameters)) {
      for (const p of sig.parameters) {
        const pLabel = field(p, 'label');
        const param: monaco.languages.ParameterInformation = {
          label:
            (Array.isArray(pLabel) &&
              pLabel.length === 2 &&
              typeof pLabel[0] === 'number' &&
              typeof pLabel[1] === 'number'
              ? [pLabel[0], pLabel[1]]
              : asString(pLabel)) ?? '',
        };
        const pDoc = docText(field(p, 'documentation'));
        if (pDoc) param.documentation = pDoc;
        info.parameters.push(param);
      }
    }
    const activeParameter =
      asNumber(field(sig, 'activeParameter', 'active_parameter')) ??
      asNumber(field(sig, 'activeParameter'));
    if (activeParameter !== undefined) info.activeParameter = activeParameter;
    signatures.push(info);
  }
  if (signatures.length === 0) return null;
  return {
    signatures,
    activeSignature: Math.max(0, asNumber(field(res, 'activeSignature', 'active_signature')) ?? 0),
    activeParameter: Math.max(0, asNumber(field(res, 'activeParameter', 'active_parameter')) ?? 0),
  };
}

/**
 * LSP InlayHint ? monaco.languages.InlayHint.
 * Monaco positions are 1-based (IPosition: "line number (starts at 1)") so the
 * LSP 0-based position gets +1 on both axes - same conversion as markers.
 */
function inlayHintFromLsp(item: unknown): monaco.languages.InlayHint | null {
  if (typeof item !== 'object' || item === null) return null;
  const pos = field(item, 'position') as { line?: unknown; character?: unknown } | undefined;
  if (
    !pos ||
    typeof pos.line !== 'number' ||
    typeof pos.character !== 'number' ||
    !Number.isFinite(pos.line) ||
    pos.line < 0
  ) {
    return null;
  }
  let label = '';
  const rawLabel = field(item, 'label');
  if (typeof rawLabel === 'string') {
    label = rawLabel;
  } else if (Array.isArray(rawLabel)) {
    // InlayHintLabelPart[] - flatten to the concatenated text.
    label = rawLabel.map((p) => asString(typeof p === 'string' ? p : field(p, 'value')) ?? '').join('');
  }
  if (!label) return null;

  const hint: monaco.languages.InlayHint = {
    position: { lineNumber: pos.line + 1, column: Math.max(1, pos.character + 1) },
    label,
    paddingLeft: field(item, 'paddingLeft', 'padding_left') === true,
    paddingRight: field(item, 'paddingRight', 'padding_right') === true,
  };
  const kind = asNumber(field(item, 'kind'));
  if (kind === 1) hint.kind = monaco.languages.InlayHintKind.Type;
  else if (kind === 2) hint.kind = monaco.languages.InlayHintKind.Parameter;
  const tooltip = docText(field(item, 'tooltip'));
  if (tooltip) hint.tooltip = tooltip;
  return hint;
}

/**
 * Register one provider on an API that may not exist. `monaco.languages` grew
 * these registrars over several releases and trimmed builds (and the test
 * doubles) omit some of them; a missing registrar must cost that one feature,
 * not the whole language's provider set.
 */
function registerOptional(register: unknown, languageId: string, provider: unknown): void {
  if (typeof register !== 'function') return;
  try {
    const handle = (register as (id: string, provider: unknown) => unknown)(languageId, provider);
    if (handle && typeof (handle as monaco.IDisposable).dispose === 'function') {
      optionalProviders.push(handle as monaco.IDisposable);
    }
  } catch {
    /* feature unavailable in this monaco build */
  }
}

export function registerLspProviders(languageId: string, ext: string) {
  if (registered.has(languageId) || !ext) return;
  registered.add(languageId);
  const client = getLspClient();
  // Palette entries for organize imports / extract / inline, once per session.
  // The registry is a plain map keyed by id, so these coexist with the palette's
  // own seed list; seeding here (not at module scope) is what keeps the
  // monacoSetup ? editorCommands cycle off the initialisation path.
  ensureEditorCommands();
  // A swallowed start failure is invisible: the status bar keeps showing the
  // language, completion/semantic providers are registered against a server that
  // never answers, and nothing anywhere records why. console.error is forwarded
  // verbatim into ~/.haru/logs by the frontend log bridge, so a production-only
  // failure finally leaves a trace to read.
  const startServer = () =>
    client.startServer(ext).catch((e: unknown) => {
      console.error(`[lsp] failed to start server for "${ext}" (${languageId})`, e);
    });

  void startServer();

  // Monaco 0.56's public CompletionItem type has no `data` field, but
  // completionItem/resolve needs the exact LSP item back — its `data` is the
  // handle the server resolves against. A WeakMap keeps that association
  // without smuggling an undocumented property through the public type.
  const completionItems = new WeakMap<monaco.languages.CompletionItem, LspCompletionItem>();

  monaco.languages.registerCompletionItemProvider(languageId, {
    triggerCharacters: ['.', ':', '"', "'", '/', '@'],
    provideCompletionItems: async (model, position) => {
      if (!isFileModel(model)) return { suggestions: [] };
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const items = (await client.getCompletionsTyped(ext, uri, position.lineNumber - 1, position.column - 1)) as LspCompletionItem[];
        if (!Array.isArray(items)) return { suggestions: [] };
        // The fallback range: the word monaco measured at the caret. Every
        // server item is offered against THIS unless it carries its own range,
        // because a server's range is the one its text was computed for - a
        // snippet's `${1:name}` lands at the offsets the server meant, not at
        // wherever monaco guessed the token ended.
        const word = model.getWordUntilPosition(position);
        const wordRange: monaco.IRange = {
          startLineNumber: position.lineNumber,
          endLineNumber: position.lineNumber,
          startColumn: word.startColumn,
          endColumn: word.endColumn,
        };
        return {
          suggestions: items
            .filter((i) => i && typeof i.label === 'string' && i.label.length > 0)
            .map((i): monaco.languages.CompletionItem => {
              // `textEdit` wins over `insert_text`: when a server sends both they
              // are the same string, and the edit is the one that knows its range.
              const textEdit = field(i, 'textEdit', 'text_edit');
              const editText = asString(field(textEdit, 'newText', 'new_text'));
              const insertText = editText ?? i.insert_text ?? i.label;
              const item: monaco.languages.CompletionItem = {
                label: i.label,
                kind: kindMap[i.kind ?? 1] ?? monaco.languages.CompletionItemKind.Text,
                detail: i.detail,
                documentation: completionDocumentation(i.documentation),
                insertText,
                // Reuses the grammar sniff above: the backend sends no
                // `insertTextFormat`, so the placeholder syntax is the only
                // signal that this is a snippet.
                insertTextRules: insertTextRule(insertText),
                range: serverRange(field(textEdit, 'range')) ?? wordRange,
              };
              // Server-side ranking and matching, which monaco otherwise throws
              // away. `sortText` is how a server says "this one first";
              // `filterText` is what the typed characters are matched against,
              // which differs from the label for an auto-import item (labelled
              // with the symbol, typed as a module path).
              const sortText = asString(field(i, 'sortText', 'sort_text'));
              if (sortText) item.sortText = sortText;
              const filterText = asString(field(i, 'filterText', 'filter_text'));
              if (filterText) item.filterText = filterText;
              if (field(i, 'preselect') === true) item.preselect = true;
              const additionalTextEdits = serverAdditionalEdits(
                field(i, 'additionalTextEdits', 'additional_text_edits'),
              );
              if (additionalTextEdits.length > 0) item.additionalTextEdits = additionalTextEdits;
              // Only items the server marked with `data` have something to
              // resolve; a plain item must not cost a round trip.
              if (i.data !== undefined) completionItems.set(item, i);
              return item;
            }),
        };
      } catch {
        return { suggestions: [] };
      }
    },
    // Monaco asks for this when the suggest widget focuses an item. Servers use
    // it to defer expensive documentation, and some put the real text edit or
    // auto-import edits here rather than in the initial list.
    resolveCompletionItem: async (item) => {
      const raw = completionItems.get(item);
      if (!raw || !client.completionResolveSupport(ext)) return item;
      const resolved = await client.resolveCompletionItem(ext, raw);
      if (!resolved) return item;
      const documentation = completionDocumentation(field(resolved, 'documentation'));
      if (documentation !== undefined) item.documentation = documentation;
      const detail = asString(field(resolved, 'detail'));
      if (detail) item.detail = detail;
      const edits = serverAdditionalEdits(
        field(resolved, 'additionalTextEdits', 'additional_text_edits'),
      );
      if (edits.length > 0) item.additionalTextEdits = edits;
      const textEdit = field(resolved, 'textEdit', 'text_edit');
      const resolvedText =
        asString(field(textEdit, 'newText', 'new_text')) ??
        asString(field(resolved, 'insertText', 'insert_text'));
      if (resolvedText) {
        item.insertText = resolvedText;
        item.insertTextRules = insertTextRule(resolvedText);
      }
      const range = serverRange(field(textEdit, 'range'));
      if (range) item.range = range;
      return item;
    },
  });

  monaco.languages.registerHoverProvider(languageId, {
    provideHover: async (model, position) => {
      if (!isFileModel(model)) return null;
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const res = (await client.getHover(ext, uri, position.lineNumber - 1, position.column - 1)) as {
          contents?: { value?: string; kind?: string }[] | { value?: string } | string;
          range?: { start: { line: number; character: number }; end: { line: number; character: number } };
        } | null;
        if (!res) return null;
        let text = '';
        if (typeof res.contents === 'string') text = res.contents;
        else if (Array.isArray(res.contents)) {
          text = res.contents.map((c) => c?.value ?? '').filter(Boolean).join('\n\n');
        } else if (res.contents && typeof res.contents.value === 'string') text = res.contents.value;
        if (!text) return null;
        // The client advertises `contentFormat: [markdown, plaintext]` and every
        // server honours it, so the text is markdown - passed as a plain string
        // monaco would print the ``` fences and the type signature verbatim.
        const value: monaco.IMarkdownString = { value: text };
        return { contents: [value], range: res.range ? toRange({ range: res.range }) : undefined };
      } catch {
        return null;
      }
    },
  });

  monaco.languages.registerDefinitionProvider(languageId, {
    provideDefinition: async (model, position) => {
      if (!isFileModel(model)) return null;
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const res = (await client.getDefinition(ext, uri, position.lineNumber - 1, position.column - 1)) as unknown;
        return locationsFromLsp(res);
      } catch {
        return null;
      }
    },
  });

  monaco.languages.registerReferenceProvider(languageId, {
    provideReferences: async (model, position) => {
      if (!isFileModel(model)) return [];
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const res = (await client.getReferences(ext, uri, position.lineNumber - 1, position.column - 1)) as unknown;
        return locationsFromLsp(res);
      } catch {
        return null;
      }
    },
  });

  // Declaration / type definition / implementation. Declared as client
  // capabilities and wired to monaco's providers; without them a server that
  // implements all three had no way to answer from this editor.
  const navigationAt = async (
    fetch: (uri: string, line: number, column: number) => Promise<unknown>,
    model: monaco.editor.ITextModel,
    position: monaco.Position,
  ): Promise<monaco.languages.Location[] | null> => {
    if (!isFileModel(model)) return null;
    const uri = pathToUri(model.uri.path || model.uri.toString());
    try {
      return locationsFromLsp(await fetch(uri, position.lineNumber - 1, position.column - 1));
    } catch {
      return null;
    }
  };

  const declarationProvider: monaco.languages.DeclarationProvider = {
    provideDeclaration: (model, position) =>
      navigationAt((uri, line, column) => client.getDeclaration(ext, uri, line, column), model, position),
  };
  const typeDefinitionProvider: monaco.languages.TypeDefinitionProvider = {
    provideTypeDefinition: (model, position) =>
      navigationAt((uri, line, column) => client.getTypeDefinition(ext, uri, line, column), model, position),
  };
  const implementationProvider: monaco.languages.ImplementationProvider = {
    provideImplementation: (model, position) =>
      navigationAt((uri, line, column) => client.getImplementation(ext, uri, line, column), model, position),
  };
  registerOptional(monaco.languages.registerDeclarationProvider, languageId, declarationProvider);
  registerOptional(monaco.languages.registerTypeDefinitionProvider, languageId, typeDefinitionProvider);
  registerOptional(monaco.languages.registerImplementationProvider, languageId, implementationProvider);

  // Occurrence highlighting from the server instead of word matching —
  // `occurrencesHighlight: 'singleFile'` in the editor options asks for exactly
  // this provider.
  const highlightProvider: monaco.languages.DocumentHighlightProvider = {
    provideDocumentHighlights: async (model, position) => {
      if (!isFileModel(model)) return [];
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const res = (await client.getDocumentHighlight(ext, uri, position.lineNumber - 1, position.column - 1)) as unknown;
        if (!Array.isArray(res)) return [];
        const out: monaco.languages.DocumentHighlight[] = [];
        for (const h of res as { range?: LspRangeLike; kind?: number }[]) {
          if (!h?.range) continue;
          const range = toRange({ range: h.range });
          // A zero-width highlight paints nothing and is what servers return
          // for a caret with no symbol under it.
          if (range.startLineNumber !== range.endLineNumber || range.startColumn !== range.endColumn) {
            out.push({
              range,
              kind: h.kind === 2
                ? monaco.languages.DocumentHighlightKind.Write
                : h.kind === 1
                  ? monaco.languages.DocumentHighlightKind.Read
                  : monaco.languages.DocumentHighlightKind.Text,
            });
          }
        }
        return out;
      } catch {
        return [];
      }
    },
  };
  registerOptional(monaco.languages.registerDocumentHighlightProvider, languageId, highlightProvider);

  // Server-computed folding (import blocks, doc-comment runs, regions). On its
  // own monaco only folds brackets and indentation.
  const foldingProvider: monaco.languages.FoldingRangeProvider = {
    provideFoldingRanges: async (model) => {
      if (!isFileModel(model)) return null;
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const raw = await client.getFoldingRanges(ext, uri, model.getLineCount());
        const out: monaco.languages.FoldingRange[] = [];
        for (const r of raw ?? []) {
          const rec = r as { start?: unknown; end?: unknown; kind?: unknown };
          const start = asNumber(rec.start);
          const end = asNumber(rec.end);
          if (start === undefined || end === undefined || end <= start) continue;
          // LSP lines are 0-based and folding hides everything after the
          // start line, so a range starting on its own first line would hide
          // that line too.
          const range: monaco.languages.FoldingRange = { start: start + 2, end: end + 1 };
          const kind = asString(rec.kind);
          if (kind === 'comment') range.kind = monaco.languages.FoldingRangeKind.Comment;
          else if (kind === 'imports') range.kind = monaco.languages.FoldingRangeKind.Imports;
          else if (kind === 'region') range.kind = monaco.languages.FoldingRangeKind.Region;
          out.push(range);
        }
        return out;
      } catch {
        return null;
      }
    },
  };
  registerOptional(monaco.languages.registerFoldingRangeProvider, languageId, foldingProvider);

  // -- Semantic tokens --
  // The single biggest reason the editor read as monochrome: nothing ever asked
  // a server for them. Monaco merges these on top of the line's Monarch tokens
  // (TokenizationTextModelPart.getLineTokens), so a server's classification wins
  // on every token it reports and the tokenizer keeps the rest - a server with
  // no semantic support answers nothing and the tokenizer stands alone.
  //
  // The cache is keyed by model version and by the resultId monaco hands back,
  // so a re-request for a state the server already answered costs nothing.
  const semanticEmitter = new monaco.Emitter<void>();
  const semanticCache = new Map<string, { version: number; resultId: string; data: Uint32Array }>();
  const semanticWatchers: monaco.IDisposable[] = [];
  const EMPTY_SEMANTIC: monaco.languages.SemanticTokens = { data: new Uint32Array(0) };
  let semanticDebounce: ReturnType<typeof setTimeout> | null = null;

  const scheduleSemanticRefresh = (delay = 250) => {
    if (semanticDebounce) clearTimeout(semanticDebounce);
    semanticDebounce = setTimeout(() => {
      semanticDebounce = null;
      semanticEmitter.fire();
    }, delay);
  };

  const watchSemanticModel = (model: monaco.editor.ITextModel) => {
    if (model.isDisposed() || model.getLanguageId() !== languageId) return;
    semanticWatchers.push(
      model.onDidChangeContent(() => {
        // Monaco shifts the tokens it already holds across an edit, so only a
        // refetch makes them correct again.
        semanticCache.delete(pathToUri(model.uri.path || model.uri.toString()));
        scheduleSemanticRefresh();
      }),
    );
  };
  semanticWatchers.push(monaco.editor.onDidCreateModel(watchSemanticModel));
  for (const m of monaco.editor.getModels()) watchSemanticModel(m);

  // A save is the cheapest moment for a server to recompute: rust-analyzer
  // re-reads cargo metadata, gopls re-resolves the module graph. Monaco's
  // standalone API has no save event, so the backend's file watcher reports it
  // (it also covers agent writes) and the client turns it into an epoch bump.
  const unsubscribe = useLspStore.subscribe((s, prev) => {
    if (s.semanticEpoch === prev.semanticEpoch) return;
    if (s.semanticEpochExt && s.semanticEpochExt !== ext) return;
    semanticCache.clear();
    scheduleSemanticRefresh(0);
  });
  semanticWatchers.push({ dispose: unsubscribe });
  optionalProviders.push({
    dispose: () => {
      if (semanticDebounce) clearTimeout(semanticDebounce);
      semanticCache.clear();
      for (const d of semanticWatchers.splice(0)) {
        try {
          d.dispose();
        } catch {
          /* model already gone */
        }
      }
    },
  });

  const semanticProvider: monaco.languages.DocumentSemanticTokensProvider = {
    getLegend: () => SEMANTIC_TOKEN_LEGEND,
    onDidChange: semanticEmitter.event,
    provideDocumentSemanticTokens: async (model, lastResultId) => {
      if (!isFileModel(model)) return EMPTY_SEMANTIC;
      // The same URI the document was announced with in didOpen - a server keys
      // its per-document state by exact string, so a "cleaner" encoding here
      // would ask about a document it has never seen.
      const key = pathToUri(model.uri.path || model.uri.toString());
      const version = model.getVersionId();
      const hit = semanticCache.get(key);
      if (hit && hit.version === version && hit.resultId === lastResultId) {
        return { data: hit.data, resultId: hit.resultId };
      }
      const res = await client.getSemanticTokens(ext, key, String(version));
      // The document moved on (or closed) while the request was in flight: the
      // answer describes a state that no longer exists.
      if (model.isDisposed() || model.getVersionId() !== version) return EMPTY_SEMANTIC;
      if (!res) {
        semanticCache.delete(key);
        return EMPTY_SEMANTIC;
      }
      semanticCache.set(key, { version, resultId: res.resultId, data: res.data });
      return { data: res.data, resultId: res.resultId };
    },
    releaseDocumentSemanticTokens: () => {},
  };
  registerOptional(monaco.languages.registerDocumentSemanticTokensProvider, languageId, semanticProvider);

  monaco.languages.registerDocumentSymbolProvider(languageId, {
    provideDocumentSymbols: async (model) => {
      if (!isFileModel(model)) return [];
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const res = (await client.getDocumentSymbolsTyped(ext, uri)) as unknown[];
        return res
          .map((s) => symbolFromLsp(s as Parameters<typeof symbolFromLsp>[0]))
          .filter((s): s is monaco.languages.DocumentSymbol => s !== null);
      } catch {
        return [];
      }
    },
  });

  // -- Signature help --
  monaco.languages.registerSignatureHelpProvider(languageId, {
    signatureHelpTriggerCharacters: ['(', ','],
    signatureHelpRetriggerCharacters: [')'],
    provideSignatureHelp: async (model, position) => {
      if (!isFileModel(model)) return null;
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        // monaco Position is 1-based ? LSP 0-based
        const res = await client.getSignatureHelpTyped(ext, uri, position.lineNumber - 1, position.column - 1);
        if (!res) return null;
        const value = signatureHelpFromLsp(res);
        if (!value) return null;
        return { value, dispose: () => {} };
      } catch {
        return null;
      }
    },
  });

  // -- Inlay hints --
  // Cache the last model's hints; invalidate on content change and re-request
  // 400 ms later via the onDidChangeInlayHints emitter. Toggling the
  // inlayHints setting invalidates + refreshes immediately.
  const hintEmitter = new monaco.Emitter<void>();
  const hintWatchers: monaco.IDisposable[] = [];
  let hintDebounce: ReturnType<typeof setTimeout> | null = null;
  let hintCacheUri: string | null = null;
  let hintCache: monaco.languages.InlayHint[] = [];

  const invalidateHints = () => {
    hintCacheUri = null;
    hintCache = [];
  };
  const scheduleHintRefresh = () => {
    if (hintDebounce) clearTimeout(hintDebounce);
    hintDebounce = setTimeout(() => {
      hintDebounce = null;
      hintEmitter.fire();
    }, 400);
  };
  const watchModelContent = (model: monaco.editor.ITextModel) => {
    if (model.isDisposed() || model.getLanguageId() !== languageId) return;
    hintWatchers.push(
      model.onDidChangeContent(() => {
        invalidateHints();
        scheduleHintRefresh();
      }),
    );
  };
  hintWatchers.push(monaco.editor.onDidCreateModel(watchModelContent));
  for (const m of monaco.editor.getModels()) watchModelContent(m);
  const settingsUnsub = useEditorSettings.subscribe((s, prev) => {
    if (s.inlayHints !== prev.inlayHints) {
      invalidateHints();
      hintEmitter.fire();
    }
  });
  hintWatchers.push({ dispose: () => settingsUnsub() });

  monaco.languages.registerInlayHintsProvider(languageId, {
    displayName: `haru-lsp:${ext}`,
    onDidChangeInlayHints: hintEmitter.event,
    provideInlayHints: async (model) => {
      if (!isFileModel(model)) return null;
      if (!useEditorSettings.getState().inlayHints) return { hints: [], dispose: () => {} };
      const uri = pathToUri(model.uri.path || model.uri.toString());
      if (hintCacheUri === uri) return { hints: hintCache, dispose: () => {} };
      try {
        // Full-document range. LSP wants a 0-based end character equal to the
        // last line's length; monaco getLineMaxColumn(lastLine) is that +1.
        const lastLine = model.getLineCount();
        const res = await client.sendSafeRequest(ext, 'textDocument/inlayHint', {
          textDocument: { uri },
          range: {
            start: { line: 0, character: 0 },
            end: { line: lastLine - 1, character: model.getLineMaxColumn(lastLine) - 1 },
          },
        });
        const items = Array.isArray(res)
          ? res
          : Array.isArray(field(res, 'hints'))
            ? (field(res, 'hints') as unknown[])
            : [];
        const hints: monaco.languages.InlayHint[] = [];
        for (const item of items) {
          const mapped = inlayHintFromLsp(item);
          if (mapped) hints.push(mapped);
        }
        hintCacheUri = uri;
        hintCache = hints;
        return { hints, dispose: () => {} };
      } catch {
        return null;
      }
    },
  });

  // -- Code actions --
  // Fetch once per invocation; resolveCodeAction applies the WorkspaceEdit
  // through applyWorkspaceEdit (open models undoable, closed files written by
  // the backend) and returns the action WITHOUT an edit payload.
  let lastIndexByAction = new WeakMap<monaco.languages.CodeAction, number>();
  let lastCodeActionRequest: CodeActionRequest | null = null;
  const emptyCodeActionList = (): monaco.languages.CodeActionList =>
    ({ actions: [], dispose: () => {} }) as unknown as monaco.languages.CodeActionList;

  monaco.languages.registerCodeActionProvider(
    languageId,
    {
      provideCodeActions: async (model, range) => {
        if (!isFileModel(model)) return emptyCodeActionList();
        const uri = pathToUri(model.uri.path || model.uri.toString());
        try {
          const diagnostics = useLspStore.getState().getDiagnostics(uri);
          const request: CodeActionRequest = {
            uri,
            line: range.startLineNumber - 1,
            column: range.startColumn - 1,
            diagnostics,
          };
          const rawActions = await client.getCodeActions(
            ext,
            uri,
            request.line,
            request.column,
            diagnostics,
          );
          if (!Array.isArray(rawActions) || rawActions.length === 0) return emptyCodeActionList();
          lastCodeActionRequest = request;
          const indexByAction = new WeakMap<monaco.languages.CodeAction, number>();
          const actions: monaco.languages.CodeAction[] = [];
          rawActions.forEach((raw, i) => {
            const title = asString(field(raw, 'title')) ?? `Action ${i + 1}`;
            const kind = normalizeCodeActionKind(field(raw, 'kind'));
            const diags = markerDataFromDiags(field(raw, 'diagnostics'));
            const action: monaco.languages.CodeAction = {
              title,
              isPreferred: field(raw, 'isPreferred', 'is_preferred') === true,
            };
            if (kind) action.kind = kind;
            if (diags.length > 0) action.diagnostics = diags;
            // No `action.command`: an LSP command is {title, command, arguments}
            // while monaco's is {id, title, arguments}, so passing it straight
            // through produced an action monaco could not execute - and
            // resolveCodeAction already runs the command server-side through
            // `lsp_apply_code_action`, so running it again here would apply a
            // server-side action twice.
            indexByAction.set(action, i);
            actions.push(action);
          });
          lastIndexByAction = indexByAction;
          return { actions, dispose: () => {} } as unknown as monaco.languages.CodeActionList;
        } catch {
          return emptyCodeActionList();
        }
      },
      resolveCodeAction: async (codeAction) => {
        const idx = lastIndexByAction.get(codeAction);
        if (idx === undefined) return codeAction;
        try {
          // The backend keys `lsp_apply_code_action` on the last code-action
          // list it fetched *for this server*, so an index from an earlier
          // lightbulb (a second request, another file) points at the wrong
          // entry. Re-fetching the same range and matching on the title makes
          // the index unambiguous; the stale one is only used if the server no
          // longer offers the action.
          const applied = await client.applyCodeActionByTitle(ext, idx, codeAction.title, lastCodeActionRequest);
          if (applied) await applyWorkspaceEdit(normalizeWorkspaceEdit(applied));
        } catch {
          /* failures already surfaced via addNotification */
        }
        // Work has been applied - never attach an edit payload, otherwise
        // monaco would try to apply it a second time.
        return codeAction;
      },
    },
    { providedCodeActionKinds: ['quickfix', 'refactor', 'source'] },
  );

  // -- Rename --
  // The WorkspaceEdit is applied here (open models via pushEditOperations ?
  // undo still works; closed files via the backend) and an empty edit list is
  // returned so monaco does not apply anything a second time.
  monaco.languages.registerRenameProvider(languageId, {
    provideRenameEdits: async (model, position, newName) => {
      if (!isFileModel(model)) return null;
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const res = await client.rename(ext, uri, position.lineNumber - 1, position.column - 1, newName);
        if (!res) return null;
        await applyWorkspaceEdit(normalizeWorkspaceEdit(res));
        return { edits: [] };
      } catch {
        return null;
      }
    },
  });

  monaco.languages.registerDocumentFormattingEditProvider(languageId, {
    provideDocumentFormattingEdits: async (model) => {
      if (!isFileModel(model)) return [];
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const edits = (await client.formatDocument(ext, uri)) as { range: { start: { line: number; character: number }; end: { line: number; character: number } }; newText: string }[];
        if (!Array.isArray(edits)) return [];
        return edits.map((e) => ({ range: toRange(e), text: e.newText }));
      } catch {
        return [];
      }
    },
  });

  // Format Selection. Monaco only runs `editor.action.formatSelection` when a
  // range formatter is registered; without this the context-menu item and
  // Ctrl+K Ctrl+F existed but did nothing.
  registerOptional(monaco.languages.registerDocumentRangeFormattingEditProvider, languageId, {
    provideDocumentRangeFormattingEdits: async (model: monaco.editor.ITextModel, range: monaco.Range) => {
      if (!isFileModel(model)) return [];
      const uri = pathToUri(model.uri.path || model.uri.toString());
      try {
        const edits = (await client.formatRange(ext, uri, {
          start: { line: range.startLineNumber - 1, character: range.startColumn - 1 },
          end: { line: range.endLineNumber - 1, character: range.endColumn - 1 },
        })) as { range: { start: { line: number; character: number }; end: { line: number; character: number } }; newText: string }[];
        if (!Array.isArray(edits)) return [];
        return edits.map((e) => ({ range: toRange(e), text: e.newText }));
      } catch {
        return [];
      }
    },
  });

  // -- Code lens --
  // Reference metrics above functions/methods, from the index
  // (codeLens.ts) rather than `textDocument/codeLens`, which the servers each
  // gate behind a client setting HARU does not send.
  //
  // The provider never blocks typing: a request for a model version that is not
  // cached answers `[]` immediately and kicks the fetch off in the background;
  // when the answer lands, `onDidChangeCodeLenses` makes monaco ask again and
  // this time the cache is warm. A slow or dead index therefore costs a moment of
  // no lenses, never a frozen editor.
  const lensCache = new Map<string, { version: number; lenses: monaco.languages.CodeLens[] }>();
  const lensInFlight = new Set<string>();
  const lensWatchers: monaco.IDisposable[] = [];
  let lensDebounce: ReturnType<typeof setTimeout> | null = null;
  // `CodeLensProvider.onDidChange` is `IEvent<this>`, so the event payload is
  // the provider itself - the emitter cannot be built before the object it
  // carries. Assigned immediately after the literal; every `fire` is a
  // no-op until then, and nothing fires during registration.
  const lensEmitter = new monaco.Emitter<monaco.languages.CodeLensProvider>();
  let lensProviderRef: monaco.languages.CodeLensProvider | null = null;
  const lensesChanged = () => {
    if (lensProviderRef) lensEmitter.fire(lensProviderRef);
  };

  const scheduleLensRefresh = (delay = 400) => {
    if (lensDebounce) clearTimeout(lensDebounce);
    lensDebounce = setTimeout(() => {
      lensDebounce = null;
      lensesChanged();
    }, delay);
  };

  const primeCodeLenses = async (model: monaco.editor.ITextModel, uri: string, version: number) => {
    // The index is per-project; without a root there is nothing to ask.
    const dir = client.getWorkspaceRoot();
    if (!dir) return;
    const symbols = await fetchCodeLensSymbols(dir, uriToFsPath(uri));
    // The document moved on (or closed) while the query ran: the answer
    // describes a version that no longer exists.
    if (model.isDisposed() || model.getVersionId() !== version) return;
    const built = buildCodeLenses(symbols, {
      lineCount: model.getLineCount(),
      isBlankLine: (line) => (model.getLineContent(line) ?? '').trim().length === 0,
    });
    lensCache.set(uri, {
      version,
      lenses: built.map((lens) => ({
        range: {
          startLineNumber: lens.line,
          startColumn: lens.column,
          endLineNumber: lens.line,
          endColumn: lens.column,
        },
        // `id: ''` is the honest way to say "text, not a button": monaco renders
        // a command with an id as a clickable <a> and one without as a <span>
        // (codeLensWidget.js, the `lens.command.id` branch). There is no action
        // to point at - the standalone build registers no find-references - so a
        // clickable lens that does nothing would be a lie the cursor invites.
        command: { id: '', title: lens.text, tooltip: lens.tooltip },
      })),
    });
    lensesChanged();
  };

  const watchLensModel = (model: monaco.editor.ITextModel) => {
    if (model.isDisposed() || model.getLanguageId() !== languageId) return;
    const uri = pathToUri(model.uri.path || model.uri.toString());
    lensWatchers.push(
      model.onDidChangeContent(() => {
        lensCache.delete(uri);
        scheduleLensRefresh();
      }),
      // ITextModel has no `onDidDispose`; `onWillDispose` is the model-side
      // event, and dropping the cache entry here is what stops a closed file
      // from holding its lenses for the life of the session.
      model.onWillDispose(() => lensCache.delete(uri)),
    );
  };
  lensWatchers.push(monaco.editor.onDidCreateModel(watchLensModel));
  for (const m of monaco.editor.getModels()) watchLensModel(m);

  optionalProviders.push({
    dispose: () => {
      if (lensDebounce) clearTimeout(lensDebounce);
      lensCache.clear();
      lensInFlight.clear();
      for (const d of lensWatchers.splice(0)) {
        try {
          d.dispose();
        } catch {
          /* model already gone */
        }
      }
    },
  });

  const codeLensProvider: monaco.languages.CodeLensProvider = {
    onDidChange: lensEmitter.event,
    provideCodeLenses: async (model) => {
      if (!isFileModel(model)) return { lenses: [] };
      const uri = pathToUri(model.uri.path || model.uri.toString());
      const version = model.getVersionId();
      const hit = lensCache.get(uri);
      if (hit && hit.version === version) return { lenses: hit.lenses };
      if (!lensInFlight.has(uri)) {
        lensInFlight.add(uri);
        void primeCodeLenses(model, uri, version)
          .catch(() => {
            /* no index, no project, or a dead DB - lenses stay absent */
          })
          .finally(() => lensInFlight.delete(uri));
      }
      return { lenses: [] };
    },
    // Nothing to resolve: the lens is already complete (range + text), so
    // returning it unchanged is the resolve.
    resolveCodeLens: (_model, codeLens) => codeLens,
  };
  lensProviderRef = codeLensProvider;
  registerOptional(monaco.languages.registerCodeLensProvider, languageId, codeLensProvider);
}

/**
 * Location / Location[] / LocationLink[] ? monaco locations.
 *
 * `linkSupport: true` is declared in the client capabilities, so tsserver and
 * friends answer with LocationLink (`targetUri`/`targetRange`), not Location.
 * The previous version only understood `uri`/`range` and silently dropped every
 * one of them, i.e. go-to-definition returned nothing on exactly the servers
 * that had it switched on.
 */
function locationsFromLsp(res: unknown): monaco.languages.Location[] {
  if (!res) return [];
  const raw = Array.isArray(res) ? res : [(res as { result?: unknown[] }).result ?? []].flat();
  const out: monaco.languages.Location[] = [];
  for (const loc of raw as Record<string, unknown>[]) {
    if (!loc || typeof loc !== 'object') continue;
    const uri = asString(loc.uri) ?? asString(loc.targetUri);
    // A link's `targetSelectionRange` is the identifier inside the target
    // symbol; `targetRange` is the whole declaration. Both are usable, the
    // tighter one is what an editor jumps to.
    const range = field(loc, 'range') ?? field(loc, 'targetSelectionRange') ?? field(loc, 'targetRange');
    if (!uri || !range) continue;
    try {
      out.push({ uri: monaco.Uri.parse(uri), range: toRange({ range: range as LspRangeLike }) });
    } catch {
      /* a server sent something that is not a URI */
    }
  }
  return out;
}

function symbolFromLsp(s: { name?: string; kind?: number; range?: { start: { line: number; character: number }; end: { line: number; character: number } }; selectionRange?: { start: { line: number; character: number }; end: { line: number; character: number } }; children?: unknown[] }): monaco.languages.DocumentSymbol | null {
  if (!s?.name || !s.range) return null;
  const kindMapSymbol: Record<number, monaco.languages.SymbolKind> = {
    2: monaco.languages.SymbolKind.Module, 3: monaco.languages.SymbolKind.Namespace, 4: monaco.languages.SymbolKind.Package,
    5: monaco.languages.SymbolKind.Class, 6: monaco.languages.SymbolKind.Method, 7: monaco.languages.SymbolKind.Property,
    8: monaco.languages.SymbolKind.Field, 9: monaco.languages.SymbolKind.Constructor, 11: monaco.languages.SymbolKind.Interface,
    12: monaco.languages.SymbolKind.Function, 13: monaco.languages.SymbolKind.Variable, 14: monaco.languages.SymbolKind.Constant,
    25: monaco.languages.SymbolKind.Struct, 26: monaco.languages.SymbolKind.Event,
  };
  return {
    name: s.name,
    kind: kindMapSymbol[s.kind ?? 13] ?? monaco.languages.SymbolKind.Variable,
    range: toRange({ range: s.range }),
    selectionRange: toRange({ range: s.selectionRange ?? s.range }),
    children: (s.children ?? [])
      .map((c) => symbolFromLsp(c as Parameters<typeof symbolFromLsp>[0]))
      .filter((c): c is monaco.languages.DocumentSymbol => c !== null),
    detail: '',
    tags: [],
  };
}

// -- Editor session lifecycle -------------------------------------------------
// Called by haruStore.selectProject() on project switch (task 8).
// Accepts the new project path so haruStore does not need to be imported here
// (avoids a circular dependency). Pass project.path when calling.
export function resetEditorSession(projectPath = ''): void {
  const normProject = projectPath.replace(/\\/g, '/');

  for (const model of monaco.editor.getModels()) {
    const uriStr = model.uri.toString();
    if (uriStr.startsWith('view:')) continue; // never dispose view: namespace
    const filePath = uriStr
      .replace(/^file:\/\/\/?/, '')
      .replace(/^\/([A-Za-z]:)/, '$1')
      .replace(/\\/g, '/');
    if (normProject && filePath.startsWith(normProject)) continue;
    const ext = extForName(filePath.split(/[/\\]/).pop() ?? '');
    if (ext) void getLspClient().didClose(ext, uriStr);
    model.dispose();
  }

  openedPaths.clear();
  resetProviderRegistry();

  // Lazy-import to avoid a static cycle: agentDecorations pulls in the agent
  // event bus. A literal specifier keeps the import analyzable (Vite code-splits
  // it as a real chunk instead of leaving a runtime-only `@vite-ignore` path).
  void import('./agentDecorations')
    .then((m) => m.clearAllAgentLocks())
    .catch(() => {});
}

export { monaco };
