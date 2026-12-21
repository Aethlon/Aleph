/**
 * Canonical workbench inventory.
 *
 * `registry.ts` in the task vocabulary: every canonical component name maps to
 * the one file that owns it and to how complete that ownership is.
 *
 * - `canonical`: implemented here and usable by both surfaces.
 * - `adapter`: a re-export of an implementation that still lives in a surface
 *   (or in another package); the name is stable, the code is not moved yet.
 * - `surface`: intentionally surface-specific; the workbench owns no shared
 *   version because the two surfaces do not agree on a contract.
 * - `missing`: named but not built.
 *
 * `MISSING.md` explains the non-canonical entries.
 */

export type WorkbenchEntryStatus = 'canonical' | 'adapter' | 'surface' | 'missing';

export interface WorkbenchEntry {
  /** Canonical name from the inventory. */
  name: string;
  /** Path relative to `frontend/src/packages/workbench/`, or an external path. */
  file: string;
  status: WorkbenchEntryStatus;
  note?: string;
}

export const WORKBENCH_INVENTORY: WorkbenchEntry[] = [
  // Foundation
  { name: 'AppShell', file: 'shell/WorkbenchShell.tsx', status: 'canonical' },
  { name: 'AppTopBar', file: 'shell/AppTopBar.tsx', status: 'canonical' },
  { name: 'WindowControls', file: 'adapters/WindowControls.tsx', status: 'adapter', note: 'components/WindowControls' },
  { name: 'SurfaceSwitch', file: 'navigation/SurfaceSwitch.tsx', status: 'canonical' },
  { name: 'SurfaceHost', file: 'adapters/SurfaceHost.tsx', status: 'adapter', note: 'agent-window/SurfaceHost' },
  { name: 'SurfacePane', file: 'shell/SurfacePane.tsx', status: 'canonical' },

  // Navigation
  { name: 'ActivityBar', file: 'navigation/ActivityBar.tsx', status: 'canonical' },
  { name: 'SidebarFrame', file: 'navigation/SidebarFrame.tsx', status: 'canonical' },
  { name: 'SidebarHeader', file: 'navigation/SidebarParts.tsx', status: 'canonical' },
  { name: 'SidebarSection', file: 'navigation/SidebarParts.tsx', status: 'canonical' },
  { name: 'SidebarItem', file: 'navigation/SidebarParts.tsx', status: 'canonical' },
  { name: 'SidebarFooter', file: 'navigation/SidebarParts.tsx', status: 'canonical' },
  { name: 'NavigationStack', file: 'navigation/NavigationStack.tsx', status: 'canonical' },

  // Layout
  { name: 'WorkspaceLayout', file: 'layout/WorkspaceLayout.tsx', status: 'canonical' },
  { name: 'SplitPane', file: 'layout/SplitPane.tsx', status: 'canonical' },
  { name: 'DockPanel', file: 'layout/DockPanel.tsx', status: 'canonical' },
  { name: 'DockTabs', file: 'layout/DockTabs.tsx', status: 'canonical' },
  { name: 'PanelContainer', file: 'layout/PanelContainer.tsx', status: 'canonical' },
  { name: 'PanelLauncher', file: 'layout/PanelLauncher.tsx', status: 'canonical' },
  { name: 'PanelActions', file: 'layout/PanelActions.tsx', status: 'canonical' },
  { name: 'TabStrip', file: 'layout/TabStrip.tsx', status: 'canonical' },
  { name: 'WorkspaceTab', file: 'layout/WorkspaceTab.tsx', status: 'canonical' },

  // Status
  { name: 'StatusBar', file: 'status/StatusBar.tsx', status: 'canonical' },
  { name: 'StatusBarItem', file: 'status/StatusBarItem.tsx', status: 'canonical' },

  // Providers / persistence / notifications
  { name: 'KeyboardShortcutProvider', file: 'providers/KeyboardShortcutProvider.tsx', status: 'canonical' },
  { name: 'WorkspaceRestore', file: 'persistence/workspaceRestore.ts', status: 'canonical' },
  { name: 'NotificationHost', file: 'notifications/NotificationHost.tsx', status: 'canonical' },

  // Adapters
  { name: 'ProjectSwitcher', file: 'adapters/ProjectSwitcher.tsx', status: 'adapter', note: 'layouts/workspace/ProjectSwitcher' },
  { name: 'ProjectPicker', file: 'adapters/ProjectPicker.tsx', status: 'adapter', note: 'ADE dialog + IDE hub picker' },
  { name: 'CommandPalette', file: 'adapters/CommandPalette.tsx', status: 'adapter', note: 'components/command-palette/CommandPalette' },
];

export type WorkbenchEntryCounts = Record<WorkbenchEntryStatus, number>;

export function countWorkbenchEntries(entries: WorkbenchEntry[] = WORKBENCH_INVENTORY): WorkbenchEntryCounts {
  const counts: WorkbenchEntryCounts = { canonical: 0, adapter: 0, surface: 0, missing: 0 };
  for (const entry of entries) counts[entry.status] += 1;
  return counts;
}

export function workbenchEntry(name: string): WorkbenchEntry | null {
  return WORKBENCH_INVENTORY.find((entry) => entry.name === name) ?? null;
}
