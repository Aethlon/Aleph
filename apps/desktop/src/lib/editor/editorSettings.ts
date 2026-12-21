// Standalone editor feature settings. Deliberately NOT part of the main
// persisted app store - separate storage key so editor toggles survive
// project switches and store migrations untouched.
import { create } from 'zustand';
import { persist } from 'zustand/middleware';

/**
 * `off` never wraps. `on` wraps at `wordWrapColumn` even if that is wider than
 * the window. `bounded` wraps at whichever is narrower, the column or the
 * viewport - the right default, because it gives code a readable measure on an
 * ultrawide without letterboxing it on a laptop.
 */
export type EditorWordWrap = 'off' | 'on' | 'bounded';
export type EditorRenderWhitespace = 'none' | 'boundary' | 'selection' | 'trailing' | 'all';
export type EditorBracketGuides = 'none' | 'bracketPairs';

export interface EditorFontFamily {
  id: string;
  label: string;
  /** CSS font-family value handed straight to monaco's `fontFamily` option. */
  stack: string;
}

export const BUILTIN_EDITOR_FONT_FAMILIES: EditorFontFamily[] = [
  { id: 'jetbrains', label: 'JetBrains Mono', stack: '"JetBrains Mono", "Cascadia Code", ui-monospace, monospace' },
  { id: 'cascadia', label: 'Cascadia Code', stack: '"Cascadia Code", "JetBrains Mono", ui-monospace, monospace' },
  { id: 'system', label: 'System monospace', stack: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace' },
];

/**
 * The live family list, not a frozen one: a font the user installs at runtime
 * has to reach the editor's dropdown, and `EditorTab` reads this array rather
 * than a copy, so the installed half is written in place here instead of in the
 * tab (which builds its options once at module scope).
 */
export const EDITOR_FONT_FAMILIES: EditorFontFamily[] = [...BUILTIN_EDITOR_FONT_FAMILIES];

export const INSTALLED_EDITOR_FONT_PREFIX = 'installed:';

interface InstalledEditorFont {
  fileName: string;
  family: string;
  label: string;
  italic?: boolean;
}

/** Swap the installed half of {@link EDITOR_FONT_FAMILIES} for the current set. */
export function registerInstalledEditorFonts(fonts: readonly InstalledEditorFont[]): void {
  const installed = fonts.map<EditorFontFamily>((f) => ({
    id: `${INSTALLED_EDITOR_FONT_PREFIX}${f.fileName}`,
    label: f.label,
    stack: `"${f.family.replace(/"/g, '')}", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace`,
  }));
  EDITOR_FONT_FAMILIES.length = 0;
  EDITOR_FONT_FAMILIES.push(...installed, ...BUILTIN_EDITOR_FONT_FAMILIES);
}

// The editor shares the app's 9–22px scale so one number describes the whole
// UI, and defaults a step below the app base because code wants slightly less
// leading than prose. Editor zoom (0.6x–1.8x) is still there for anyone who
// wants to push past these bounds on a per-project basis.
export const EDITOR_FONT_SIZE_MIN = 9;
export const EDITOR_FONT_SIZE_MAX = 22;
export const EDITOR_LINE_HEIGHT_MIN = 20;
export const EDITOR_LINE_HEIGHT_MAX = 56;

/**
 * Bounds for the wrapping column.
 *
 * This is the fix for "the edges are way too stretched": with `wordWrap` on and
 * no `wordWrapColumn`, monaco falls back to its own default and a wide monitor
 * still yields lines far past a readable measure. The floor is 60 so a wrapped
 * line always has room for an indent plus a short expression; the ceiling is
 * 200 because past that a "column" is a full ultrawide again.
 */
export const EDITOR_WORD_WRAP_COLUMN_MIN = 60;
export const EDITOR_WORD_WRAP_COLUMN_MAX = 200;
export const EDITOR_TAB_SIZE_OPTIONS = [2, 4, 8] as const;

export const EDITOR_ZOOM_MIN = 0.6;
export const EDITOR_ZOOM_MAX = 1.8;
export const EDITOR_ZOOM_STEP = 0.1;
export const EDITOR_ZOOM_RESET = 1;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

/** Next zoom step in `direction`, already rounded and clamped for the store. */
export function nextEditorZoom(current: number, direction: 1 | -1): number {
  const raw = (Number.isFinite(current) ? current : EDITOR_ZOOM_RESET) + direction * EDITOR_ZOOM_STEP;
  return Math.round(clamp(raw, EDITOR_ZOOM_MIN, EDITOR_ZOOM_MAX) * 100) / 100;
}

export const EDITOR_SETTINGS_DEFAULTS = {
  // Pinned to the built-in, not EDITOR_FONT_FAMILIES[0]: the installed half is
  // written in at runtime, so index 0 is whatever the user installed last.
  fontFamily: BUILTIN_EDITOR_FONT_FAMILIES[0].id,
  fontSize: 13,
  lineHeight: 20,
  tabSize: 2,
  wordWrap: 'bounded' as EditorWordWrap,
  // Only consulted while wordWrap is 'on' or 'bounded'; ignored when 'off'.
  // 140 rather than a tighter number because the editor keeps its full pane
  // width - this is the only thing setting the measure, so it should use the
  // room a typical dock actually has.
  wordWrapColumn: 140,
  renderWhitespace: 'selection' as EditorRenderWhitespace,
  minimap: true,
  stickyScroll: true,
  bracketGuides: 'bracketPairs' as EditorBracketGuides,
  editorZoom: EDITOR_ZOOM_RESET,
  formatOnSave: true,
  inlayHints: true,
  gitBlame: true,
  gitBlameHud: true,
  gitInlineBlame: true,
  gitCommitHover: true,
  gitUncommittedGutter: true,
  gitFileHistory: true,
  gitLineHistory: true,
  gitPreviousRevisionCompare: true,
  gitBranchComparison: true,
  gitPrCommitNavigation: true,
  // VS Code Error Lens-style inline diagnostics. On by default because it is
  // the fastest way to see *why* a line is underlined; the setting is there for
  // anyone who prefers the gutter-only view.
  errorLens: true,
  // Modal editing is opt-in. The Vim layer is lazy-loaded on first use, so a
  // user who never turns it on pays no bundle or startup cost.
  vimMode: false,
};

/**
 * The groups the Editor tab renders, as store fields.
 *
 * A group is the unit both the layout and "reset this group" work in, so the
 * two can never disagree about which fields belong where - the old tab listed
 * "Wrapping and whitespace", "Editor" and "Git blame" as separate sections with
 * no field list behind them, and the reset button only knew about all of them.
 */
export type EditorSettingsGroup = 'text' | 'layout' | 'rendering' | 'onSave' | 'zoom';

export const EDITOR_GROUP_FIELDS: Record<EditorSettingsGroup, ReadonlyArray<keyof EditorSettingsDefaults>> = {
  text: ['fontFamily', 'fontSize', 'lineHeight'],
  layout: ['tabSize', 'wordWrap', 'wordWrapColumn', 'minimap', 'stickyScroll'],
  rendering: ['renderWhitespace', 'bracketGuides', 'inlayHints', 'errorLens', 'vimMode'],
  onSave: ['formatOnSave', 'gitBlame', 'gitBlameHud'],
  zoom: ['editorZoom'],
};

export type EditorSettingsDefaults = typeof EDITOR_SETTINGS_DEFAULTS;

export interface EditorSettingsState {
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  tabSize: number;
  wordWrap: EditorWordWrap;
  wordWrapColumn: number;
  renderWhitespace: EditorRenderWhitespace;
  minimap: boolean;
  stickyScroll: boolean;
  bracketGuides: EditorBracketGuides;
  /** Multiplier applied on top of fontSize/lineHeight (Ctrl +/- / Ctrl 0). */
  editorZoom: number;
  formatOnSave: boolean;
  inlayHints: boolean;
  gitBlame: boolean;
  gitBlameHud: boolean;
  gitInlineBlame: boolean;
  gitCommitHover: boolean;
  gitUncommittedGutter: boolean;
  gitFileHistory: boolean;
  gitLineHistory: boolean;
  gitPreviousRevisionCompare: boolean;
  gitBranchComparison: boolean;
  gitPrCommitNavigation: boolean;
  errorLens: boolean;
  vimMode: boolean;
  setFontFamily: (id: string) => void;
  setFontSize: (size: number) => void;
  setLineHeight: (height: number) => void;
  setTabSize: (size: number) => void;
setWordWrap: (value: EditorWordWrap) => void;
toggleWordWrap: () => void;
setWordWrapColumn: (column: number) => void;
  setRenderWhitespace: (value: EditorRenderWhitespace) => void;
  setMinimap: (value: boolean) => void;
  toggleMinimap: () => void;
  setStickyScroll: (value: boolean) => void;
  setBracketGuides: (value: EditorBracketGuides) => void;
  setEditorZoom: (zoom: number) => void;
  zoomBy: (direction: 1 | -1) => void;
  resetEditorZoom: () => void;
  setFormatOnSave: (value: boolean) => void;
  setInlayHints: (value: boolean) => void;
  setGitBlame: (value: boolean) => void;
  setGitBlameHud: (value: boolean) => void;
  setGitInlineBlame: (value: boolean) => void;
  setGitCommitHover: (value: boolean) => void;
  setGitUncommittedGutter: (value: boolean) => void;
  setGitFileHistory: (value: boolean) => void;
  setGitLineHistory: (value: boolean) => void;
  setGitPreviousRevisionCompare: (value: boolean) => void;
  setGitBranchComparison: (value: boolean) => void;
  setGitPrCommitNavigation: (value: boolean) => void;
  setErrorLens: (value: boolean) => void;
  setVimMode: (value: boolean) => void;
  resetEditorSettings: () => void;
  /** Put one group back to its defaults, leaving the other groups alone. */
  resetEditorGroup: (group: EditorSettingsGroup) => void;
}

/** CSS font stack for a stored fontFamily id (unknown ids fall back to the default). */
export function editorFontStack(id: string): string {
  // Falls back to the *built-in* default, not EDITOR_FONT_FAMILIES[0]: an id
  // whose font was uninstalled must resolve to JetBrains Mono, never to an
  // unrelated family that happens to sit at the head of the list.
  return EDITOR_FONT_FAMILIES.find((f) => f.id === id)?.stack ?? BUILTIN_EDITOR_FONT_FAMILIES[0].stack;
}

/**
 * The pixel size monaco is handed, as the settings preview must show it.
 *
 * Mirrors `buildEditorOptions` (monacoSetup.ts) exactly - the preview claiming a
 * size the editor does not use is worse than no preview. `editorOptions.test.ts`
 * asserts the two agree, because this is the one place the formula is duplicated.
 */
export function editorFontPx(s: Pick<EditorSettingsSnapshot, 'fontSize' | 'editorZoom'>): number {
  const zoom = Number.isFinite(s.editorZoom) ? s.editorZoom : EDITOR_ZOOM_RESET;
  return Math.max(6, Math.round(s.fontSize * zoom));
}

/** Line height monaco is handed - see {@link editorFontPx}. */
export function editorLineHeightPx(s: Pick<EditorSettingsSnapshot, 'fontSize' | 'lineHeight' | 'editorZoom'>): number {
  const zoom = Number.isFinite(s.editorZoom) ? s.editorZoom : EDITOR_ZOOM_RESET;
  return Math.max(editorFontPx(s) + 2, Math.round(s.lineHeight * zoom));
}

/**
 * The persisted subset - what `buildEditorOptions` needs. Selecting this object
 * keeps a re-render to the one settings change instead of every field.
 */
export type EditorSettingsSnapshot = Omit<
  EditorSettingsState,
  | 'setFontFamily'
  | 'setFontSize'
  | 'setLineHeight'
  | 'setTabSize'
  | 'setWordWrap'
  | 'toggleWordWrap'
  | 'setWordWrapColumn'
  | 'setRenderWhitespace'
  | 'setMinimap'
  | 'toggleMinimap'
  | 'setStickyScroll'
  | 'setBracketGuides'
  | 'setEditorZoom'
  | 'zoomBy'
  | 'resetEditorZoom'
  | 'setFormatOnSave'
  | 'setInlayHints'
  | 'setGitBlame'
  | 'setGitBlameHud'
  | 'setGitInlineBlame'
  | 'setGitCommitHover'
  | 'setGitUncommittedGutter'
  | 'setGitFileHistory'
  | 'setGitLineHistory'
  | 'setGitPreviousRevisionCompare'
  | 'setGitBranchComparison'
  | 'setGitPrCommitNavigation'
  | 'setErrorLens'
  | 'setVimMode'
  | 'resetEditorSettings'
  | 'resetEditorGroup'
>;

/**
 * Narrow the full store state to the persisted subset. Exported so the editor
 * surface and its tests read the same field list instead of each keeping their
 * own copy of it.
 */
export function selectEditorSettingsSnapshot(s: EditorSettingsState): EditorSettingsSnapshot {
  return {
    fontFamily: s.fontFamily,
    fontSize: s.fontSize,
    lineHeight: s.lineHeight,
    tabSize: s.tabSize,
    wordWrap: s.wordWrap,
    wordWrapColumn: s.wordWrapColumn,
    renderWhitespace: s.renderWhitespace,
    minimap: s.minimap,
    stickyScroll: s.stickyScroll,
    bracketGuides: s.bracketGuides,
    editorZoom: s.editorZoom,
    formatOnSave: s.formatOnSave,
    inlayHints: s.inlayHints,
    gitBlame: s.gitBlame,
    gitBlameHud: s.gitBlameHud,
    gitInlineBlame: s.gitInlineBlame,
    gitCommitHover: s.gitCommitHover,
    gitUncommittedGutter: s.gitUncommittedGutter,
    gitFileHistory: s.gitFileHistory,
    gitLineHistory: s.gitLineHistory,
    gitPreviousRevisionCompare: s.gitPreviousRevisionCompare,
    gitBranchComparison: s.gitBranchComparison,
    gitPrCommitNavigation: s.gitPrCommitNavigation,
    errorLens: s.errorLens,
    vimMode: s.vimMode,
  };
}

export const useEditorSettings = create<EditorSettingsState>()(
  persist(
    (set, get) => ({
      ...EDITOR_SETTINGS_DEFAULTS,

      setFontFamily: (id) => set({ fontFamily: id }),
      setFontSize: (size) =>
        set({ fontSize: Math.round(clamp(size, EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX)) }),
      setLineHeight: (height) =>
        set({ lineHeight: Math.round(clamp(height, EDITOR_LINE_HEIGHT_MIN, EDITOR_LINE_HEIGHT_MAX)) }),
      setTabSize: (size) => set({ tabSize: clamp(Math.round(size), 1, 8) }),
setWordWrap: (value) =>
    set({ wordWrap: value === 'off' ? 'off' : value === 'bounded' ? 'bounded' : 'on' }),
toggleWordWrap: () => set({ wordWrap: get().wordWrap === 'off' ? 'bounded' : 'off' }),
setWordWrapColumn: (column) =>
    set({
      wordWrapColumn: Math.round(
        clamp(column, EDITOR_WORD_WRAP_COLUMN_MIN, EDITOR_WORD_WRAP_COLUMN_MAX),
      ),
    }),
      setRenderWhitespace: (value) => set({ renderWhitespace: value }),
      setMinimap: (value) => set({ minimap: value }),
      toggleMinimap: () => set({ minimap: !get().minimap }),
      setStickyScroll: (value) => set({ stickyScroll: value }),
      setBracketGuides: (value) => set({ bracketGuides: value === 'none' ? 'none' : 'bracketPairs' }),
      setEditorZoom: (zoom) => set({ editorZoom: Math.round(clamp(zoom, EDITOR_ZOOM_MIN, EDITOR_ZOOM_MAX) * 100) / 100 }),
      zoomBy: (direction) => set({ editorZoom: nextEditorZoom(get().editorZoom, direction) }),
      resetEditorZoom: () => set({ editorZoom: EDITOR_ZOOM_RESET }),
      setFormatOnSave: (value) => set({ formatOnSave: value }),
      setInlayHints: (value) => set({ inlayHints: value }),
      setGitBlame: (value) => set({ gitBlame: value }),
      setGitBlameHud: (value) => set({ gitBlameHud: value }),
      setGitInlineBlame: (value) => set({ gitInlineBlame: value }),
      setGitCommitHover: (value) => set({ gitCommitHover: value }),
      setGitUncommittedGutter: (value) => set({ gitUncommittedGutter: value }),
      setGitFileHistory: (value) => set({ gitFileHistory: value }),
      setGitLineHistory: (value) => set({ gitLineHistory: value }),
      setGitPreviousRevisionCompare: (value) => set({ gitPreviousRevisionCompare: value }),
      setGitBranchComparison: (value) => set({ gitBranchComparison: value }),
      setGitPrCommitNavigation: (value) => set({ gitPrCommitNavigation: value }),
      setErrorLens: (value) => set({ errorLens: value }),
      setVimMode: (value) => set({ vimMode: value }),
      resetEditorSettings: () => set({ ...EDITOR_SETTINGS_DEFAULTS }),
      resetEditorGroup: (group) => {
        const patch: Partial<EditorSettingsState> = {};
        for (const key of EDITOR_GROUP_FIELDS[group]) {
          (patch as Record<string, unknown>)[key] = EDITOR_SETTINGS_DEFAULTS[key];
        }
        set(patch);
      },
    }),
    {
      name: 'haru-editor-settings',
      // Shallow merge with defaults keeps new toggles (gitBlame*, editorZoom)
      // working for users whose persisted state predates them.
      partialize: (s) => ({
        fontFamily: s.fontFamily,
        fontSize: s.fontSize,
        lineHeight: s.lineHeight,
        tabSize: s.tabSize,
        wordWrap: s.wordWrap,
        wordWrapColumn: s.wordWrapColumn,
        renderWhitespace: s.renderWhitespace,
        minimap: s.minimap,
        stickyScroll: s.stickyScroll,
        bracketGuides: s.bracketGuides,
        editorZoom: s.editorZoom,
        formatOnSave: s.formatOnSave,
        inlayHints: s.inlayHints,
        gitBlame: s.gitBlame,
        gitBlameHud: s.gitBlameHud,
        gitInlineBlame: s.gitInlineBlame,
        gitCommitHover: s.gitCommitHover,
        gitUncommittedGutter: s.gitUncommittedGutter,
        gitFileHistory: s.gitFileHistory,
        gitLineHistory: s.gitLineHistory,
        gitPreviousRevisionCompare: s.gitPreviousRevisionCompare,
        gitBranchComparison: s.gitBranchComparison,
        gitPrCommitNavigation: s.gitPrCommitNavigation,
        errorLens: s.errorLens,
        vimMode: s.vimMode,
      }),
      // Bounds moved (the 18px floor), so a value persisted under the old range
      // is re-clamped on load instead of surviving as a number no control can
      // produce or display.
      merge: (persisted, current) => {
        const saved = (persisted ?? {}) as Partial<EditorSettingsSnapshot>;
        return {
          ...current,
          ...saved,
          fontSize: clamp(Math.round(saved.fontSize ?? current.fontSize), EDITOR_FONT_SIZE_MIN, EDITOR_FONT_SIZE_MAX),
          lineHeight: clamp(Math.round(saved.lineHeight ?? current.lineHeight), EDITOR_LINE_HEIGHT_MIN, EDITOR_LINE_HEIGHT_MAX),
          tabSize: clamp(Math.round(saved.tabSize ?? current.tabSize), 1, 8),
wordWrapColumn: clamp(
          Math.round(saved.wordWrapColumn ?? current.wordWrapColumn),
          EDITOR_WORD_WRAP_COLUMN_MIN,
          EDITOR_WORD_WRAP_COLUMN_MAX,
        ),
          editorZoom: Math.round(clamp(saved.editorZoom ?? current.editorZoom, EDITOR_ZOOM_MIN, EDITOR_ZOOM_MAX) * 100) / 100,
        };
      },
    },
  ),
);
