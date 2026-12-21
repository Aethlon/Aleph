import { useShallow } from 'zustand/react/shallow';
import {
  useEditorSettings,
  EDITOR_FONT_FAMILIES,
  EDITOR_FONT_SIZE_MIN,
  EDITOR_FONT_SIZE_MAX,
  EDITOR_LINE_HEIGHT_MIN,
  EDITOR_LINE_HEIGHT_MAX,
  EDITOR_WORD_WRAP_COLUMN_MIN,
  EDITOR_WORD_WRAP_COLUMN_MAX,
  EDITOR_TAB_SIZE_OPTIONS,
  EDITOR_ZOOM_MIN,
  EDITOR_ZOOM_MAX,
  EDITOR_ZOOM_RESET,
  EDITOR_SETTINGS_DEFAULTS,
  EDITOR_GROUP_FIELDS,
  editorFontStack,
  editorFontPx,
  editorLineHeightPx,
  selectEditorSettingsSnapshot,
  type EditorSettingsGroup,
  type EditorRenderWhitespace,
  type EditorBracketGuides,
} from '../../../lib/editor/editorSettings';
import {
  Section,
  SettingRow,
  Switch,
  NumberSlider,
  Segmented,
  GhostButton,
  ResetGroupButton,
  KbdList,
  CustomDropdown,
  F,
} from '../../../packages/settings/shared';

/* --- Option lists --- */

const RENDER_WHITESPACE: { value: EditorRenderWhitespace; label: string }[] = [
  { value: 'none', label: 'None' },
  { value: 'boundary', label: 'Boundary' },
  { value: 'selection', label: 'Selection' },
  { value: 'trailing', label: 'Trailing' },
  { value: 'all', label: 'All' },
];

const BRACKET_GUIDES: { value: EditorBracketGuides; label: string }[] = [
  { value: 'bracketPairs', label: 'Bracket pairs' },
  { value: 'none', label: 'None' },
];

const FONT_OPTIONS = EDITOR_FONT_FAMILIES.map((f) => ({ value: f.id, label: f.label }));

const SHORTCUTS: { label: string; keys: string }[] = [
  { label: 'Save the file', keys: 'Ctrl S' },
  { label: 'Add the next occurrence to the selection', keys: 'Ctrl D' },
  { label: 'Select every occurrence of the word', keys: 'Ctrl Shift L' },
  { label: 'Put a cursor on every selected line', keys: 'Shift Alt I' },
  { label: 'Add a cursor (Alt+click, Alt+Shift+drag for a column)', keys: 'Alt' },
  { label: 'Zoom the editor text in / out / reset', keys: 'Ctrl + - 0' },
  { label: 'Duplicate the line', keys: 'Shift Alt ?' },
  { label: 'Move the line up or down', keys: 'Alt ? ?' },
  { label: 'Toggle line comment', keys: 'Ctrl /' },
  { label: 'Toggle word wrap', keys: 'Alt Z' },
  { label: 'Format the document', keys: 'Shift Alt F' },
  { label: 'Find and replace', keys: 'Ctrl F' },
  { label: 'Peek the definition / all references', keys: 'F12 / Ctrl Shift F12' },
  { label: 'Find all references', keys: 'Ctrl Shift K' },
  { label: 'Toggle the diff for this file', keys: 'Ctrl Shift D' },
  { label: 'Editor actions on right-click', keys: 'Menu' },
];

const SAMPLE = 'const greeting = "haru";\nfunction main() {\n  return greeting.trim();\n}';

/* --- Live preview --- */

/**
 * A faithful styled sample, not a second monaco instance.
 *
 * Two editors on one page means two workers, two model registries and a second
 * font-metrics pass for a three-line snippet - and monaco's own web fonts are
 * loaded on its own schedule, so the preview would show a fallback face for the
 * first second and lie about the setting during exactly the moment the user is
 * dragging the slider. The sample is rendered with the SAME resolved stack and
 * the SAME zoomed pixel sizes `buildEditorOptions` hands monaco
 * ({@link editorFontPx} / {@link editorLineHeightPx}), which is what makes it a
 * preview rather than a decoration.
 */
function TextPreview({ fontFamily, fontSize, lineHeight, editorZoom }: {
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  editorZoom: number;
}) {
  const stack = editorFontStack(fontFamily);
  const px = editorFontPx({ fontSize, editorZoom });
  const lh = editorLineHeightPx({ fontSize, lineHeight, editorZoom });
  return (
    <div
      data-testid="editor-text-preview"
      style={{
        padding: '14px 16px', borderRadius: 'var(--radius-card)',
        background: 'var(--bg-deep)', boxShadow: 'var(--dock-ring)', marginTop: 4,
      }}
    >
      <pre style={{
        margin: 0,
        fontFamily: stack,
        fontSize: px,
        lineHeight: `${lh}px`,
        color: 'var(--text-main)',
        whiteSpace: 'pre-wrap',
        overflowX: 'auto',
      }}>
        {SAMPLE}
      </pre>
      <p style={{ margin: '10px 0 0', fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', fontFamily: F.sans }}>
        Live preview — {px}px text on {lh}px lines at {Math.round(editorZoom * 100)}% zoom
      </p>
    </div>
  );
}

/* --- Tab --- */

export default function EditorTab() {
  const settings = useEditorSettings(useShallow(selectEditorSettingsSnapshot));
  const actions = useEditorSettings(
    useShallow((s) => ({
      setFontFamily: s.setFontFamily,
      setFontSize: s.setFontSize,
      setLineHeight: s.setLineHeight,
      setTabSize: s.setTabSize,
      toggleWordWrap: s.toggleWordWrap,
      setWordWrapColumn: s.setWordWrapColumn,
      setRenderWhitespace: s.setRenderWhitespace,
      toggleMinimap: s.toggleMinimap,
      setStickyScroll: s.setStickyScroll,
      setBracketGuides: s.setBracketGuides,
      setInlayHints: s.setInlayHints,
      setFormatOnSave: s.setFormatOnSave,
      setGitBlame: s.setGitBlame,
      setGitBlameHud: s.setGitBlameHud,
      setErrorLens: s.setErrorLens,
      setVimMode: s.setVimMode,
      setEditorZoom: s.setEditorZoom,
      resetEditorZoom: s.resetEditorZoom,
      resetEditorSettings: s.resetEditorSettings,
      resetEditorGroup: s.resetEditorGroup,
    })),
  );

  const { fontFamily, fontSize, lineHeight, tabSize, wordWrap, wordWrapColumn, renderWhitespace } = settings;
  const { minimap, stickyScroll, bracketGuides, editorZoom } = settings;
  const { formatOnSave, inlayHints, gitBlame, gitBlameHud, errorLens, vimMode } = settings;

  const groupDirty = (group: EditorSettingsGroup): boolean =>
    EDITOR_GROUP_FIELDS[group].some(
      (key) => settings[key] !== EDITOR_SETTINGS_DEFAULTS[key],
    );

  return (
    <div style={{ color: 'var(--text-main)', fontFamily: 'var(--font-sans)' }}>
      {/* -- Text -- */}
      <Section
        title="Text"
        action={<ResetGroupButton label="text" dirty={groupDirty('text')} onReset={() => actions.resetEditorGroup('text')} />}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow label="Font family" hint="The face used for code in the editor" stacked>
            <div style={{ width: '100%', maxWidth: 340 }}>
              <CustomDropdown
                value={fontFamily}
                onChange={actions.setFontFamily}
                options={FONT_OPTIONS}
                placeholder="Select a font"
              />
            </div>
          </SettingRow>
          <SettingRow label="Font size" hint={`Base size before zoom, ${EDITOR_FONT_SIZE_MIN}–${EDITOR_FONT_SIZE_MAX}px`}>
            <NumberSlider
              ariaLabel="Editor font size"
              value={fontSize}
              min={EDITOR_FONT_SIZE_MIN}
              max={EDITOR_FONT_SIZE_MAX}
              suffix="px"
              onChange={actions.setFontSize}
            />
          </SettingRow>
          <SettingRow label="Line height" hint={`Pixels per line of code, ${EDITOR_LINE_HEIGHT_MIN}–${EDITOR_LINE_HEIGHT_MAX}px`}>
            <NumberSlider
              ariaLabel="Editor line height"
              value={lineHeight}
              min={EDITOR_LINE_HEIGHT_MIN}
              max={EDITOR_LINE_HEIGHT_MAX}
              suffix="px"
              onChange={actions.setLineHeight}
            />
          </SettingRow>
          <TextPreview
            fontFamily={fontFamily}
            fontSize={fontSize}
            lineHeight={lineHeight}
            editorZoom={editorZoom}
          />
        </div>
      </Section>

      {/* -- Layout -- */}
      <Section
        title="Layout"
        action={<ResetGroupButton label="layout" dirty={groupDirty('layout')} onReset={() => actions.resetEditorGroup('layout')} />}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow label="Tab size" hint="Spaces inserted when you press Tab">
            <Segmented
              ariaLabel="Editor tab size"
              value={tabSize}
              options={EDITOR_TAB_SIZE_OPTIONS.map((n) => ({ value: n, label: String(n) }))}
              onChange={actions.setTabSize}
            />
          </SettingRow>
          <SettingRow
            label="Word wrap"
            hint="Wraps long lines at the column below instead of scrolling sideways"
          >
            <Switch
              on={wordWrap !== 'off'}
              onToggle={actions.toggleWordWrap}
              label="Word wrap"
            />
          </SettingRow>
          <SettingRow
            label="Wrap column"
            hint={`Lines wrap at ${wordWrapColumn} characters — the readable measure on a wide monitor`}
          >
            <input
              type="range"
              aria-label="Editor wrap column"
              min={EDITOR_WORD_WRAP_COLUMN_MIN}
              max={EDITOR_WORD_WRAP_COLUMN_MAX}
              step={10}
              value={wordWrapColumn}
              disabled={wordWrap === 'off'}
              onChange={(e) => actions.setWordWrapColumn(Number(e.target.value))}
              style={{ width: 160, accentColor: 'var(--accent)' }}
            />
            <input
              type="number"
              aria-label="Editor wrap column value"
              min={EDITOR_WORD_WRAP_COLUMN_MIN}
              max={EDITOR_WORD_WRAP_COLUMN_MAX}
              value={wordWrapColumn}
              disabled={wordWrap === 'off'}
              onChange={(e) => actions.setWordWrapColumn(Number(e.target.value))}
              style={{
                width: 62,
                background: 'var(--bg-card)',
                border: '1px solid var(--border)',
                borderRadius: '6px',
                color: 'var(--text-main)',
                fontFamily: F.mono,
                fontSize: 'var(--font-3xs)',
                padding: '4px 6px',
                opacity: wordWrap === 'off' ? 0.5 : 1,
              }}
            />
          </SettingRow>
          <SettingRow label="Minimap" hint="The code map down the right edge">
            <Switch on={minimap} onToggle={actions.toggleMinimap} label="Minimap" />
          </SettingRow>
          <SettingRow label="Sticky scroll" hint="Keeps the enclosing scope pinned while you scroll">
            <Switch
              on={stickyScroll}
              onToggle={() => actions.setStickyScroll(!stickyScroll)}
              label="Sticky scroll"
            />
          </SettingRow>
        </div>
      </Section>

      {/* -- Rendering -- */}
      <Section
        title="Rendering"
        action={<ResetGroupButton label="rendering" dirty={groupDirty('rendering')} onReset={() => actions.resetEditorGroup('rendering')} />}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow label="Render whitespace" hint="When dots or arrows mark spaces and tabs">
            <div style={{ maxWidth: 220 }}>
              <CustomDropdown
                value={renderWhitespace}
                onChange={(v) => actions.setRenderWhitespace(v as EditorRenderWhitespace)}
                options={RENDER_WHITESPACE}
              />
            </div>
          </SettingRow>
          <SettingRow label="Bracket guides" hint="Vertical lines for matching brackets and blocks">
            <div style={{ maxWidth: 200 }}>
              <CustomDropdown
                value={bracketGuides}
                onChange={(v) => actions.setBracketGuides(v as EditorBracketGuides)}
                options={BRACKET_GUIDES}
              />
            </div>
          </SettingRow>
          <SettingRow label="Inlay hints" hint="Type and parameter annotations from the language server">
            <Switch
              on={inlayHints}
              onToggle={() => actions.setInlayHints(!inlayHints)}
              label="Inlay hints"
            />
          </SettingRow>
          <SettingRow
            label="Inline diagnostics"
            hint="Show the first error or warning at the end of its line, like Error Lens."
          >
            <Switch
              on={errorLens}
              onToggle={() => actions.setErrorLens(!errorLens)}
              label="Inline diagnostics"
            />
          </SettingRow>
          <SettingRow
            label="Vim mode"
            hint="Modal editing with normal, insert, visual and ex commands. Loaded only when enabled."
          >
            <Switch
              on={vimMode}
              onToggle={() => actions.setVimMode(!vimMode)}
              label="Vim mode"
            />
          </SettingRow>
        </div>
      </Section>

      {/* -- On save -- */}
      <Section
        title="On save"
        action={<ResetGroupButton label="on save" dirty={groupDirty('onSave')} onReset={() => actions.resetEditorGroup('onSave')} />}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow label="Format on save" hint="Runs the language server's formatter before writing">
            <Switch
              on={formatOnSave}
              onToggle={() => actions.setFormatOnSave(!formatOnSave)}
              label="Format on save"
            />
          </SettingRow>
          <SettingRow label="Blame gutter" hint="A commit-age dot beside every line">
            <Switch
              on={gitBlame}
              onToggle={() => actions.setGitBlame(!gitBlame)}
              label="Blame gutter"
            />
          </SettingRow>
          <SettingRow label="Blame hover card" hint="Commit summary that follows the cursor line">
            <Switch
              on={gitBlameHud}
              onToggle={() => actions.setGitBlameHud(!gitBlameHud)}
              label="Blame hover card"
            />
          </SettingRow>
        </div>
      </Section>

      {/* -- Zoom -- */}
      {/* No per-group reset chip here on purpose: the group has one member, and
          the explicit "Reset zoom" button under the control is the same action
          with a visible label. */}
      <Section title="Zoom">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <SettingRow
            label="Editor zoom"
            hint="A multiplier on the font size and line height — Ctrl + and − to change, Ctrl 0 to reset"
          >
            <NumberSlider
              ariaLabel="Editor zoom"
              value={editorZoom}
              min={EDITOR_ZOOM_MIN}
              max={EDITOR_ZOOM_MAX}
              step={0.1}
              suffix="%"
              inputScale={100}
              onChange={actions.setEditorZoom}
            />
          </SettingRow>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <GhostButton onClick={actions.resetEditorZoom} title={`Back to ${Math.round(EDITOR_ZOOM_RESET * 100)}%`}>
              Reset zoom
            </GhostButton>
          </div>
          {/* One preview for the whole tab, above: the zoom feeds the same two
              numbers it shows, so a second copy would only duplicate it. */}
        </div>
      </Section>

      <Section title="Keyboard Shortcuts">
        <KbdList items={SHORTCUTS} />
      </Section>

      <Section title="Reset">
        <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', maxWidth: 640 }}>
          <GhostButton onClick={actions.resetEditorSettings} tone="danger">
            Reset all editor settings
          </GhostButton>
          <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
            Puts every editor setting in this tab back to its default.
          </span>
        </div>
      </Section>
    </div>
  );
}
