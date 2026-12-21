/**
 * The editor settings tab must be reachable AND wired: every control has to
 * move the persisted store, and the store has to move what monaco is handed.
 * A toggle that only repaints a row would still read as "configured".
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';

// monacoSetup is imported for buildEditorOptions, and monaco-editor's real entry
// needs browser APIs jsdom does not have. The tab under test never touches
// monaco at runtime, so a structural double is enough.
vi.mock('../../../lib/editor/workers/editor.worker?worker&url', () => ({ default: 'mock-editor-worker' }));
vi.mock('../../../lib/editor/workers/ts.worker?worker&url', () => ({ default: 'mock-ts-worker' }));
vi.mock('../../../lib/editor/workers/json.worker?worker&url', () => ({ default: 'mock-json-worker' }));
vi.mock('../../../lib/editor/workers/css.worker?worker&url', () => ({ default: 'mock-css-worker' }));
vi.mock('../../../lib/editor/workers/html.worker?worker&url', () => ({ default: 'mock-html-worker' }));
vi.mock('../../../lib/editor/languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../../../lib/editor/languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));

vi.mock('monaco-editor', () => ({
  editor: {
    defineTheme: vi.fn(),
    setTheme: vi.fn(),
    getModel: vi.fn(() => null),
    getModels: vi.fn(() => []),
    setModelMarkers: vi.fn(),
    OverviewRulerLane: { Right: 1 },
  },
  Uri: { parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\/\//, '/') }) },
  KeyMod: { CtrlCmd: 0, Shift: 0, Alt: 0 },
  KeyCode: { KeyS: 0, KeyD: 0, KeyL: 0, KeyI: 0, Equal: 0, Minus: 0, Digit0: 0 },
  MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
  languages: {
    getLanguages: vi.fn(() => []),
    CompletionItemKind: { Text: 0 },
    SymbolKind: { Variable: 13 },
  },
}));

vi.mock('@monaco-editor/react', () => ({ loader: { config: vi.fn() }, default: vi.fn() }));

import { buildEditorOptions } from '../../../lib/editor/monacoSetup';
import {
  useEditorSettings,
  selectEditorSettingsSnapshot,
  EDITOR_SETTINGS_DEFAULTS,
  EDITOR_FONT_SIZE_MIN,
  EDITOR_WORD_WRAP_COLUMN_MIN,
  EDITOR_WORD_WRAP_COLUMN_MAX,
  EDITOR_FONT_SIZE_MAX,
  EDITOR_LINE_HEIGHT_MIN,
} from '../../../lib/editor/editorSettings';
import EditorTab from '../tabs/EditorTab';
import settingsRegistrySrc from '../../../packages/settings/registry.ts?raw';

function currentOptions() {
  return buildEditorOptions({
    settings: selectEditorSettingsSnapshot(useEditorSettings.getState()),
    readOnly: false,
    reducedMotion: false,
    glyphMargin: false,
  });
}

function switchFor(label: string): HTMLElement {
  const node = screen.getByRole('switch', { name: label });
  return node;
}

beforeEach(() => {
  useEditorSettings.setState({ ...EDITOR_SETTINGS_DEFAULTS });
});

afterEach(() => {
  cleanup();
});

describe('Settings ? Editor is registered in the settings nav', () => {
  it('declares an editor tab and renders it', () => {
    expect(settingsRegistrySrc).toContain("entry('editor'");
    expect(settingsRegistrySrc).toContain("'Editor'");
    expect(settingsRegistrySrc).toContain('tabs/EditorTab');
    expect(settingsRegistrySrc).toContain('createElement(EditorTab)');
  });
});

describe('editor settings tab drives the persisted store', () => {
  it('renders every configurable group', () => {
    render(<EditorTab />);
    for (const label of [
      'Font size', 'Line height', 'Tab size', 'Editor zoom',
      'Word wrap', 'Render whitespace',
      'Minimap', 'Sticky scroll', 'Bracket guides', 'Inlay hints', 'Format on save',
      'Blame gutter', 'Blame hover card',
    ]) {
      expect(screen.getByText(label), `missing control: ${label}`).toBeInTheDocument();
    }
    for (const shortcut of ['Ctrl D', 'Ctrl Shift L', 'Ctrl + - 0', 'Alt ? ?']) {
      expect(screen.getByText(shortcut), `missing shortcut: ${shortcut}`).toBeInTheDocument();
    }
  });

  it('word wrap reaches buildEditorOptions', () => {
    render(<EditorTab />);
    expect(currentOptions().wordWrap).toBe('bounded');
    fireEvent.click(switchFor('Word wrap'));
    expect(useEditorSettings.getState().wordWrap).toBe('off');
    expect(currentOptions().wordWrap).toBe('off');
  });

  it('the wrap column is a real control, and inert while wrapping is off', () => {
    render(<EditorTab />);
    const slider = screen.getByLabelText('Editor wrap column') as HTMLInputElement;
    expect(Number(slider.min)).toBe(EDITOR_WORD_WRAP_COLUMN_MIN);
    expect(Number(slider.max)).toBe(EDITOR_WORD_WRAP_COLUMN_MAX);
    expect(Number(slider.value)).toBe(EDITOR_SETTINGS_DEFAULTS.wordWrapColumn);

    fireEvent.change(slider, { target: { value: '90' } });
    expect(useEditorSettings.getState().wordWrapColumn).toBe(90);
    expect(currentOptions().wordWrapColumn).toBe(90);

    // A value the control cannot express is clamped, not stored raw.
    fireEvent.change(slider, { target: { value: '900' } });
    expect(useEditorSettings.getState().wordWrapColumn).toBe(EDITOR_WORD_WRAP_COLUMN_MAX);

    fireEvent.click(switchFor('Word wrap'));
    expect((screen.getByLabelText('Editor wrap column') as HTMLInputElement).disabled).toBe(true);
  });

  it('minimap reaches buildEditorOptions and survives a remount', () => {
    render(<EditorTab />);
    expect((currentOptions().minimap as { enabled: boolean }).enabled).toBe(true);
    fireEvent.click(switchFor('Minimap'));
    expect(useEditorSettings.getState().minimap).toBe(false);
    expect((currentOptions().minimap as { enabled: boolean }).enabled).toBe(false);
    // The value is in the persisted store, not local component state, so a tab
    // switch cannot lose it.
    cleanup();
    render(<EditorTab />);
    expect(switchFor('Minimap')).toHaveAttribute('aria-checked', 'false');
  });

  it('sticky scroll, inlay hints and format on save each reach buildEditorOptions', () => {
    render(<EditorTab />);
    fireEvent.click(switchFor('Sticky scroll'));
    fireEvent.click(switchFor('Inlay hints'));
    fireEvent.click(switchFor('Format on save'));
    const state = useEditorSettings.getState();
    expect(state.stickyScroll).toBe(false);
    expect(state.inlayHints).toBe(false);
    expect(state.formatOnSave).toBe(false);
    const opts = currentOptions();
    expect(opts.stickyScroll).toEqual({ enabled: false });
    expect(opts.inlayHints).toEqual({ enabled: 'off' });
  });

  it('the font size slider rescales what monaco is handed', () => {
    render(<EditorTab />);
    const slider = screen.getByLabelText('Editor font size') as HTMLInputElement;
    fireEvent.change(slider, { target: { value: '19' } });
    expect(useEditorSettings.getState().fontSize).toBe(19);
    expect(currentOptions().fontSize).toBe(19);
  });

  it('the editor zoom slider and reset button move the multiplier', () => {
    render(<EditorTab />);
    const zoom = screen.getByLabelText('Editor zoom') as HTMLInputElement;
    fireEvent.change(zoom, { target: { value: '1.4' } });
    expect(useEditorSettings.getState().editorZoom).toBeCloseTo(1.4, 5);
    fireEvent.click(screen.getByText('Reset zoom'));
    expect(useEditorSettings.getState().editorZoom).toBe(1);
  });

  it('tab size segments write through to buildEditorOptions', () => {
    render(<EditorTab />);
    fireEvent.click(screen.getByRole('radio', { name: '4' }));
    expect(useEditorSettings.getState().tabSize).toBe(4);
    expect(currentOptions().tabSize).toBe(4);
  });

  it('reset returns every setting to its default', () => {
    render(<EditorTab />);
    fireEvent.click(switchFor('Word wrap'));
    fireEvent.click(switchFor('Minimap'));
    expect(useEditorSettings.getState().wordWrap).toBe('off');
    fireEvent.click(screen.getByText('Reset all editor settings'));
    expect(useEditorSettings.getState().wordWrap).toBe(EDITOR_SETTINGS_DEFAULTS.wordWrap);
    expect(useEditorSettings.getState().minimap).toBe(EDITOR_SETTINGS_DEFAULTS.minimap);
  });
});

describe('the editor tab shows the value it is showing', () => {
  it('every bounded control displays its live number and accepts a typed one', () => {
    render(<EditorTab />);
    const typed = screen.getByLabelText('Editor font size value') as HTMLInputElement;
    expect(typed.value).toBe(String(useEditorSettings.getState().fontSize));

    fireEvent.change(typed, { target: { value: '20' } });
    fireEvent.blur(typed);
    expect(useEditorSettings.getState().fontSize).toBe(20);
    expect(currentOptions().fontSize).toBe(20);
    // The field is not a copy: it re-reads the store, so a change made anywhere
    // else (Ctrl +/- zoom, the command palette) is what it shows.
    expect((screen.getByLabelText('Editor font size value') as HTMLInputElement).value).toBe('20');
  });

  it('a typed value is clamped to the same bounds the slider offers', () => {
    render(<EditorTab />);
    const typed = screen.getByLabelText('Editor font size value') as HTMLInputElement;
    fireEvent.change(typed, { target: { value: '4' } });
    fireEvent.blur(typed);
    expect(useEditorSettings.getState().fontSize).toBe(EDITOR_FONT_SIZE_MIN);
  });

  it('the editor slider spans the shared 9-22px range', () => {
    render(<EditorTab />);
    const slider = screen.getByLabelText('Editor font size') as HTMLInputElement;
    expect(Number(slider.min)).toBe(9);
    expect(Number(slider.max)).toBe(22);
    // The default has to live inside the range the control can express.
    expect(EDITOR_SETTINGS_DEFAULTS.fontSize).toBeGreaterThanOrEqual(Number(slider.min));
    expect(EDITOR_SETTINGS_DEFAULTS.fontSize).toBeLessThanOrEqual(Number(slider.max));
  });

  it('a value persisted under the old bounds cannot survive a reload', () => {
    // 30px was reachable under the previous 18-32 range; 10px is now valid and
    // must be left alone, so only the genuinely out-of-range side is pinned.
    const rehydrated = rehydrateWith({ fontSize: 30, lineHeight: 12 });
    expect(rehydrated.fontSize).toBe(EDITOR_FONT_SIZE_MAX);
    expect(rehydrated.lineHeight).toBe(EDITOR_LINE_HEIGHT_MIN);
    expect(rehydrateWith({ fontSize: 10 }).fontSize).toBe(10);
  });

  it('zoom is typed in percent and resets from the visible button', () => {
    render(<EditorTab />);
    const typed = screen.getByLabelText('Editor zoom value') as HTMLInputElement;
    expect(typed.value).toBe('100');
    fireEvent.change(typed, { target: { value: '150' } });
    fireEvent.blur(typed);
    expect(useEditorSettings.getState().editorZoom).toBeCloseTo(1.5, 5);
    fireEvent.click(screen.getByText('Reset zoom'));
    expect(useEditorSettings.getState().editorZoom).toBe(1);
    expect((screen.getByLabelText('Editor zoom value') as HTMLInputElement).value).toBe('100');
  });

  it('a group reset only touches its own group', () => {
    render(<EditorTab />);
    fireEvent.change(screen.getByLabelText('Editor font size'), { target: { value: '28' } });
    fireEvent.click(switchFor('Minimap'));

    fireEvent.click(screen.getByText('Reset text'));
    expect(useEditorSettings.getState().fontSize).toBe(EDITOR_SETTINGS_DEFAULTS.fontSize);
    // Layout is a different group and must survive a text reset.
    expect(useEditorSettings.getState().minimap).toBe(false);

    fireEvent.click(screen.getByText('Reset layout'));
    expect(useEditorSettings.getState().minimap).toBe(EDITOR_SETTINGS_DEFAULTS.minimap);
  });

  it('the reset chip only appears while a group differs from its default', () => {
    render(<EditorTab />);
    expect(screen.queryByText('Reset text')).toBeNull();
    fireEvent.change(screen.getByLabelText('Editor font size'), { target: { value: '30' } });
    expect(screen.getByText('Reset text')).toBeInTheDocument();
  });

  it('the live preview reports the zoomed size monaco is handed', () => {
    render(<EditorTab />);
    fireEvent.change(screen.getByLabelText('Editor zoom'), { target: { value: '1.5' } });
    fireEvent.change(screen.getByLabelText('Editor font size'), { target: { value: '20' } });
    // 20 * 1.5 = 30px, and the preview must not claim anything else.
    expect(screen.getByTestId('editor-text-preview')).toHaveTextContent('30px text');
    expect(screen.getByTestId('editor-text-preview')).toHaveTextContent('150% zoom');
    expect(currentOptions().fontSize).toBe(30);
  });
});

/** Feed `persisted` through the store's persist `merge` the way a reload does. */
function rehydrateWith(persisted: Partial<typeof EDITOR_SETTINGS_DEFAULTS>) {
  const options = (useEditorSettings.persist as unknown as {
    getOptions: () => { merge: (a: unknown, b: unknown) => typeof EDITOR_SETTINGS_DEFAULTS };
  }).getOptions();
  return options.merge(persisted, { ...EDITOR_SETTINGS_DEFAULTS }) as typeof EDITOR_SETTINGS_DEFAULTS;
}
