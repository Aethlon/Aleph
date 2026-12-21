import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { act, cleanup, renderHook } from '@testing-library/react';
import {
  TOOL_PANEL_ACTIVE_KEY,
  TOOL_PANEL_LAST_KEY,
  TOOL_PANEL_RAIL_WIDTH,
  readActivePanel,
  resolvePanel,
  toolPanelBounds,
  useToolPanel,
} from '../toolPanel';

beforeEach(() => window.localStorage.clear());
afterEach(() => cleanup());

describe('tool panel geometry', () => {
  it('pins a closed panel to the rail width so it cannot be widened', () => {
    expect(toolPanelBounds(null)).toEqual({
      minSize: TOOL_PANEL_RAIL_WIDTH,
      maxSize: TOOL_PANEL_RAIL_WIDTH,
      collapsedSize: TOOL_PANEL_RAIL_WIDTH,
    });
  });

  it('keeps the normal dock bounds once a view is open', () => {
    const bounds = toolPanelBounds('files');
    expect(bounds.minSize).toBe(228);
    expect(bounds.maxSize).toBe(760);
    expect(bounds.collapsedSize).toBe(TOOL_PANEL_RAIL_WIDTH);
  });

});

describe('tool panel restore target', () => {
  it('restores the last view, falling back to files', () => {
    expect(resolvePanel(null, 'git')).toBe('git');
    expect(resolvePanel(null, null)).toBe('files');
  });

  it('never restores a hidden view such as artifacts', () => {
    expect(resolvePanel(null, 'artifacts')).toBe('files');
    expect(resolvePanel('artifacts', null)).toBe('files');
  });
});

describe('useToolPanel', () => {
  it('toggles off to rail-only, then an expand reopens the last view', () => {
    const { result } = renderHook(() => useToolPanel());
    expect(result.current.activePanel).toBe('files');

    act(() => result.current.setActivePanel(null));
    expect(result.current.activePanel).toBeNull();
    expect(toolPanelBounds(result.current.activePanel).maxSize).toBe(TOOL_PANEL_RAIL_WIDTH);

    act(() => {
      result.current.restorePanel();
    });
    expect(result.current.activePanel).toBe('files');
  });

  it('restores the last non-files view after it was closed', () => {
    const { result } = renderHook(() => useToolPanel());
    act(() => result.current.setActivePanel('git'));
    act(() => result.current.setActivePanel(null));
    // Closing must not forget what to reopen.
    expect(window.localStorage.getItem(TOOL_PANEL_LAST_KEY)).toBe('git');
    expect(window.localStorage.getItem(TOOL_PANEL_ACTIVE_KEY)).toBe('');

    act(() => {
      result.current.restorePanel();
    });
    expect(result.current.activePanel).toBe('git');
  });

  it('treats a stale saved layout with a null panel as rail-only', () => {
    window.localStorage.setItem(TOOL_PANEL_ACTIVE_KEY, '');
    window.localStorage.setItem(TOOL_PANEL_LAST_KEY, 'git');

    const { result } = renderHook(() => useToolPanel());
    expect(result.current.activePanel).toBeNull();
    expect(toolPanelBounds(result.current.activePanel).maxSize).toBe(TOOL_PANEL_RAIL_WIDTH);
    // The remembered view is still there for an expand.
    expect(result.current.lastPanel).toBe('git');
  });

  it('sanitizes a saved hidden view to files on boot', () => {
    window.localStorage.setItem(TOOL_PANEL_ACTIVE_KEY, 'artifacts');
    expect(readActivePanel().panel).toBe('files');

    const { result } = renderHook(() => useToolPanel());
    expect(result.current.activePanel).toBe('files');
  });
});
