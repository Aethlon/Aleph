import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { act, cleanup, renderHook } from '@testing-library/react';
import {
  TOOL_PANEL_ACTIVE_KEY,
  TOOL_PANEL_LAST_KEY,
  TOOL_PANEL_RAIL_WIDTH,
  readLastPanel,
  toolPanelBounds,
  useToolPanel,
} from '../../../layouts/toolPanel';

beforeEach(() => window.localStorage.clear());
afterEach(() => cleanup());

describe('empty side pane rule', () => {
  it('is rail-only when no panel is selected', () => {
    expect(toolPanelBounds(null)).toEqual({
      minSize: TOOL_PANEL_RAIL_WIDTH,
      maxSize: TOOL_PANEL_RAIL_WIDTH,
      collapsedSize: TOOL_PANEL_RAIL_WIDTH,
    });
  });

  it('is rail-only while a full view owns the centre', () => {
    // Git/Memory/Database/Docker render in the centre, so the side view is
    // empty even though a view id is active.
    expect(toolPanelBounds('git', { railOnly: true }).maxSize).toBe(TOOL_PANEL_RAIL_WIDTH);
    expect(toolPanelBounds('memory', { railOnly: true }).minSize).toBe(TOOL_PANEL_RAIL_WIDTH);
    // Without the flag the same view keeps normal dock bounds.
    expect(toolPanelBounds('git').maxSize).toBe(760);
  });

  it('cannot be widened by a stale persisted layout', () => {
    // A wide layout saved while a panel was open must not survive a closed
    // panel: the bounds are what clamp the resizable panel.
    window.localStorage.setItem(
      'react-resizable-panels:haru-main-layout',
      JSON.stringify({ 'tool-panel': 30, center: 40, 'chat-panel': 30 }),
    );
    window.localStorage.setItem(TOOL_PANEL_ACTIVE_KEY, '');

    const { result } = renderHook(() => useToolPanel());
    expect(result.current.activePanel).toBeNull();
    expect(toolPanelBounds(result.current.activePanel).maxSize).toBe(TOOL_PANEL_RAIL_WIDTH);
  });

  it('persists the last real panel and restores it on expand', () => {
    const first = renderHook(() => useToolPanel());
    act(() => first.result.current.setActivePanel('memory'));
    act(() => first.result.current.setActivePanel(null));

    expect(readLastPanel()).toBe('memory');
    expect(window.localStorage.getItem(TOOL_PANEL_LAST_KEY)).toBe('memory');

    act(() => {
      first.result.current.restorePanel();
    });
    expect(first.result.current.activePanel).toBe('memory');
  });

  it('does not remember hidden panels as the restore target', () => {
    const { result } = renderHook(() => useToolPanel());
    act(() => result.current.setActivePanel('git'));
    act(() => result.current.setActivePanel('debug'));
    // Debug is open, but the rail-long expand target stays Git.
    expect(result.current.activePanel).toBe('debug');
    expect(result.current.lastPanel).toBe('git');
    act(() => result.current.setActivePanel(null));
    act(() => {
      result.current.restorePanel();
    });
    expect(result.current.activePanel).toBe('git');
  });

  it('falls back to files when the remembered panel is not restorable', () => {
    window.localStorage.setItem(TOOL_PANEL_LAST_KEY, 'artifacts');
    const { result } = renderHook(() => useToolPanel());
    expect(result.current.lastPanel).toBe('files');
    act(() => result.current.setActivePanel(null));
    act(() => {
      result.current.restorePanel();
    });
    expect(result.current.activePanel).toBe('files');
  });
});
