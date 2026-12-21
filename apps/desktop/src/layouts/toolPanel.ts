import { useCallback, useRef, useState } from 'react';
import { IDE_TOOL_PANEL } from '../packages/workbench';
import type { SidebarItem } from './workspace';

/**
 * Geometry and restore rules for the IDE's left tool panel.
 *
 * The rail is always visible. When no view is open the panel must stay exactly
 * rail-wide and must not be draggable wider - a persisted layout from an older
 * session (or a drag while the panel was closed) used to leave a wide, empty
 * black pane with no content. The last non-null view is remembered separately
 * so expanding again reopens what the user had, not a blank panel.
 */
export const TOOL_PANEL_RAIL_WIDTH = IDE_TOOL_PANEL.railWidth;
export const TOOL_PANEL_DEFAULT_WIDTH = IDE_TOOL_PANEL.defaultWidth;
export const TOOL_PANEL_MIN_WIDTH = IDE_TOOL_PANEL.minWidth;
export const TOOL_PANEL_MAX_WIDTH = IDE_TOOL_PANEL.maxWidth;

export const TOOL_PANEL_LAST_KEY = 'haru-tool-panel-last';
export const TOOL_PANEL_ACTIVE_KEY = 'haru-tool-panel-active';

/**
 * Views that can actually be restored into the dock. `artifacts`, `debug` and
 * `vanta` are reachable programmatically but have no rail affordance (or open
 * another window), so restoring one would show a panel the user cannot close
 * from the rail. They fall back to files instead.
 */
const RESTORABLE_PANELS = [
  'files',
  'git',
  'memory',
  'database',
  'docker',
  'insight',
  'history',
] as const satisfies readonly SidebarItem[];

export type RestorablePanel = (typeof RESTORABLE_PANELS)[number];

export function isRestorablePanel(id: string | null | undefined): id is RestorablePanel {
  return !!id && (RESTORABLE_PANELS as readonly string[]).includes(id);
}

/** Resolve a view to restore: candidate, then last remembered, then files. */
export function resolvePanel(
  candidate: string | null | undefined,
  last: string | null | undefined,
): RestorablePanel {
  if (isRestorablePanel(candidate)) return candidate;
  if (isRestorablePanel(last)) return last;
  return 'files';
}

export interface ToolPanelBounds {
  minSize: number;
  maxSize: number;
  collapsedSize: number;
}

/**
 * Rail-only when nothing is selected: min and max both equal the rail width so
 * neither a drag nor a stale saved layout can widen an empty panel. An open
 * view keeps the normal dock bounds.
 *
 * `railOnly` covers the second empty case: a full view (Git, Memory, Database,
 * Docker) owns the centre, so the side view is empty even though a view id is
 * active. The rail stays visible and cannot be widened into a blank pane.
 */
export function toolPanelBounds(
  active: SidebarItem | null,
  options: { railOnly?: boolean } = {},
): ToolPanelBounds {
  if (active === null || options.railOnly) {
    return {
      minSize: TOOL_PANEL_RAIL_WIDTH,
      maxSize: TOOL_PANEL_RAIL_WIDTH,
      collapsedSize: TOOL_PANEL_RAIL_WIDTH,
    };
  }
  return {
    minSize: TOOL_PANEL_MIN_WIDTH,
    maxSize: TOOL_PANEL_MAX_WIDTH,
    collapsedSize: TOOL_PANEL_RAIL_WIDTH,
  };
}

function getStorage(): Storage | null {
  try {
    return typeof window !== 'undefined' ? window.localStorage : null;
  } catch {
    return null;
  }
}

function read(storage: Storage | null, key: string): string | null {
  try {
    return storage?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

function write(storage: Storage | null, key: string, value: string): void {
  try {
    storage?.setItem(key, value);
  } catch {
    /* storage can be unavailable (private mode, tests); the UI still works */
  }
}

export function readLastPanel(storage: Storage | null = getStorage()): RestorablePanel | null {
  const raw = read(storage, TOOL_PANEL_LAST_KEY);
  return isRestorablePanel(raw) ? raw : null;
}

export interface StoredActivePanel {
  /** False when nothing was ever saved, so boot can keep its historical default. */
  known: boolean;
  panel: RestorablePanel | null;
}

export function readActivePanel(storage: Storage | null = getStorage()): StoredActivePanel {
  const raw = read(storage, TOOL_PANEL_ACTIVE_KEY);
  if (raw === null) return { known: false, panel: null };
  // An empty string is the explicit "closed" state, distinct from "never saved".
  if (raw === '') return { known: true, panel: null };
  return { known: true, panel: resolvePanel(raw, null) };
}

export function writeActivePanel(panel: SidebarItem | null, storage: Storage | null = getStorage()): void {
  write(storage, TOOL_PANEL_ACTIVE_KEY, panel ?? '');
}

export function writeLastPanel(panel: SidebarItem, storage: Storage | null = getStorage()): void {
  write(storage, TOOL_PANEL_LAST_KEY, panel);
}

export interface ToolPanelState {
  activePanel: SidebarItem | null;
  /** The view an expand reopens. Never null. */
  lastPanel: RestorablePanel;
  setActivePanel: (panel: SidebarItem | null) => void;
  /** Reopen the last view (or files). Returns what was opened. */
  restorePanel: () => RestorablePanel;
}

export function useToolPanel(): ToolPanelState {
  const [activePanel, setActivePanelState] = useState<SidebarItem | null>(() => {
    const stored = readActivePanel();
    return stored.known ? stored.panel : 'files';
  });
  const lastPanelRef = useRef<RestorablePanel>(readLastPanel() ?? 'files');

  const setActivePanel = useCallback((next: SidebarItem | null) => {
    setActivePanelState(next);
    writeActivePanel(next);
    // A programmatic hidden view (artifacts, debug) must not erase the last
    // view the user can actually reopen from the rail.
    if (isRestorablePanel(next)) {
      lastPanelRef.current = next;
      writeLastPanel(next);
    }
  }, []);

  const restorePanel = useCallback((): RestorablePanel => {
    const next = resolvePanel(null, lastPanelRef.current);
    setActivePanel(next);
    return next;
  }, [setActivePanel]);

  return { activePanel, lastPanel: lastPanelRef.current, setActivePanel, restorePanel };
}
