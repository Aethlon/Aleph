/**
 * The palette entries for editor settings must actually move the persisted
 * store (and refuse when there is no text tab), otherwise they are decorative
 * rows next to a settings tab that does nothing.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { StrictMode, createElement, type ReactNode } from 'react';
import { act, renderHook } from '@testing-library/react';
import { getAllCommands, getCommand } from '../../../packages/commands/commandRegistry';
import {
  requestSettingsTab,
  takePendingSettingsTab,
  useRequestedSettingsTab,
} from '../../settings/settingsNav';
import {
  useEditorSettings,
  selectEditorSettingsSnapshot,
  EDITOR_SETTINGS_DEFAULTS,
} from '../../../lib/editor/editorSettings';

const storeState = {
  slidePanelActiveTab: 'C:/p/src/thing.ts' as string | null,
  addNotification: vi.fn(),
  setRightPanelOpen: vi.fn(),
  setTerminalVisible: vi.fn(),
  createTerminalTab: vi.fn(),
  currentDir: 'C:/p',
};
const useStore = ((selector?: (s: typeof storeState) => unknown) =>
  selector ? selector(storeState) : storeState) as unknown as {
  (selector?: (s: typeof storeState) => unknown): unknown;
  getState: () => typeof storeState;
  subscribe: () => () => void;
};
useStore.getState = () => storeState;
useStore.subscribe = () => () => {};

vi.mock('../../../store', () => ({ useStore }));
vi.mock('../../../store/haruStore', () => ({
  useHaruStore: Object.assign(
    () => ({ currentProject: { path: 'C:/p' } }),
    { getState: () => ({ currentProject: { path: 'C:/p' } }) },
  ),
}));
vi.mock('../../../lib/windowAgent', () => ({
  openAgentWindow: vi.fn().mockResolvedValue(true),
  emitToAgentWindow: vi.fn().mockResolvedValue(true),
  XW_EVENTS: { newConversation: 'haru-xw:new-conversation' },
}));

import { ensureCommandsSeeded } from '../../../lib/commands/haruCommands';

function run(id: string) {
  const cmd = getCommand(id);
  if (!cmd) throw new Error(`command not registered: ${id}`);
  return cmd.run();
}

beforeEach(() => {
  ensureCommandsSeeded();
  storeState.slidePanelActiveTab = 'C:/p/src/thing.ts';
  storeState.addNotification.mockClear();
  useEditorSettings.setState({ ...EDITOR_SETTINGS_DEFAULTS });
});

describe('editor settings palette commands', () => {
  it('every new editor command is registered', () => {
    const ids = new Set(getAllCommands().map((c) => c.id));
    for (const id of [
      'haru.toggle-minimap',
      'haru.toggle-word-wrap',
      'haru.toggle-sticky-scroll',
      'haru.toggle-inlay-hints',
      'haru.toggle-format-on-save',
      'haru.editor-zoom-in',
      'haru.editor-zoom-out',
      'haru.editor-zoom-reset',
      'haru.open-editor-settings',
      'haru.add-active-file-to-chat',
      'haru.run-active-file-in-terminal',
    ]) {
      expect(ids, `missing palette command: ${id}`).toContain(id);
    }
  });

  it('keeps debug/testing commands runnable but hidden from the palette', () => {
    for (const id of [
      'haru.open-test-explorer',
      'haru.start-debugging',
      'haru.toggle-breakpoint',
    ]) {
      expect(getCommand(id), `${id} should stay registered`).toBeTruthy();
      expect(getCommand(id)?.hidden, `${id} should be hidden from the palette`).toBe(true);
    }
  });

  it('toggles flip the persisted setting and report the new state', async () => {
    await run('haru.toggle-minimap');
    expect(useEditorSettings.getState().minimap).toBe(false);
    expect(storeState.addNotification).toHaveBeenLastCalledWith('Minimap off', 'success');

    await run('haru.toggle-word-wrap');
    expect(useEditorSettings.getState().wordWrap).toBe('off');

    await run('haru.toggle-sticky-scroll');
    expect(useEditorSettings.getState().stickyScroll).toBe(false);

    await run('haru.toggle-inlay-hints');
    expect(useEditorSettings.getState().inlayHints).toBe(false);

    await run('haru.toggle-format-on-save');
    expect(useEditorSettings.getState().formatOnSave).toBe(false);

    // The persisted snapshot is what the editor reads, so it moves with them.
    const snapshot = selectEditorSettingsSnapshot(useEditorSettings.getState());
    expect(snapshot.minimap).toBe(false);
    expect(snapshot.wordWrap).toBe('off');
  });

  it('a toggle refuses when no text file tab is active', async () => {
    storeState.slidePanelActiveTab = 'view:agents';
    await run('haru.toggle-minimap');
    expect(useEditorSettings.getState().minimap).toBe(EDITOR_SETTINGS_DEFAULTS.minimap);
    expect(storeState.addNotification).toHaveBeenLastCalledWith('No text file tab is active.', 'error');
  });

  it('editor zoom steps the multiplier and resets it', async () => {
    await run('haru.editor-zoom-in');
    expect(useEditorSettings.getState().editorZoom).toBeCloseTo(1.1, 5);
    await run('haru.editor-zoom-out');
    await run('haru.editor-zoom-out');
    expect(useEditorSettings.getState().editorZoom).toBeCloseTo(0.9, 5);
    await run('haru.editor-zoom-reset');
    expect(useEditorSettings.getState().editorZoom).toBe(1);
  });

  it('open editor settings parks the tab before the overlay mounts', async () => {
    const opened = vi.fn();
    window.addEventListener('haru:open-settings', opened, { once: true });
    await run('haru.open-editor-settings');
    expect(opened).toHaveBeenCalled();
    expect(takePendingSettingsTab('providers')).toBe('editor');
    // Nothing parked ? the overlay keeps its own default.
    expect(takePendingSettingsTab('providers')).toBe('providers');
  });

  it('a settings tab request reaches a mounted overlay', () => {
    requestSettingsTab('editor');
    const { result } = renderHook(() => useRequestedSettingsTab('providers'));
    // The parked request is consumed on mount, not left to the default.
    expect(result.current[0]).toBe('editor');

    act(() => requestSettingsTab('appearance'));
    expect(result.current[0]).toBe('appearance');

    act(() => result.current[1]('diagnostics'));
    expect(result.current[0]).toBe('diagnostics');
  });

  it('keeps the parked tab under StrictMode double-initialization', () => {
    // React StrictMode runs state initializers twice in development. A
    // consuming take() in the initializer lost the request on the first call
    // and the second call fell back to the default tab, so the bottom-left
    // quick options always opened General instead of their own section.
    requestSettingsTab('keyboard');
    const wrapper = ({ children }: { children: ReactNode }) =>
      createElement(StrictMode, null, children);
    const { result } = renderHook(() => useRequestedSettingsTab('providers'), { wrapper });
    expect(result.current[0]).toBe('keyboard');
  });

  it('add active file to chat copies the mention and focuses the composer', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.assign(navigator, { clipboard: { writeText } });
    const focusInput = vi.fn();
    window.addEventListener('haru:focus-input', focusInput, { once: true });

    await run('haru.add-active-file-to-chat');

    expect(writeText).toHaveBeenCalledWith('@src/thing.ts ');
    expect(storeState.setRightPanelOpen).toHaveBeenCalledWith(true);
    expect(focusInput).toHaveBeenCalled();
  });

  it('run active file in terminal opens a tab in the file folder', async () => {
    Object.assign(navigator, { clipboard: { writeText: vi.fn().mockResolvedValue(undefined) } });
    const { runFileInTerminal } = await import('../../editor/editorActions');

    await runFileInTerminal('C:/p/src/thing.ts', { ptyTimeoutMs: 60 });

    expect(storeState.createTerminalTab).toHaveBeenCalledWith('C:/p/src', 'Run: thing.ts');
    expect(storeState.setTerminalVisible).toHaveBeenCalledWith(true);
    // No PTY in jsdom, so the command must degrade with a message, not silence.
    expect(storeState.addNotification).toHaveBeenLastCalledWith(
      expect.stringContaining('Terminal did not come up'),
      'error',
    );
  });

  it('run file in a terminal hands a language-appropriate command to a live PTY', async () => {
    const { runFileInTerminal, runCommandFor } = await import('../../editor/editorActions');
    expect(runCommandFor('C:/p/a.ts')).toBe('npx tsx a.ts');
    expect(runCommandFor('C:/p/a.py')).toBe('python a.py');
    expect(runCommandFor('C:/p/notes.bin')).toBeNull();

    (window as unknown as { __haruActiveSession?: string | null }).__haruActiveSession = null;
    const runInPty = vi.fn();
    window.addEventListener('haru:run-in-pty', runInPty);
    // Simulate TerminalPanel publishing its PTY id while we wait.
    setTimeout(() => {
      (window as unknown as { __haruActiveSession?: string | null }).__haruActiveSession = 'pty-1';
    }, 20);

    await runFileInTerminal('C:/p/a.py', { ptyTimeoutMs: 500 });
    expect(runInPty).toHaveBeenCalledTimes(1);
    expect((runInPty.mock.calls[0][0] as CustomEvent).detail).toEqual({ command: 'python a.py' });
    (window as unknown as { __haruActiveSession?: string | null }).__haruActiveSession = null;
  });
});
