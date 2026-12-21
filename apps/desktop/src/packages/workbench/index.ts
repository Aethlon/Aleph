/**
 * `@haru/workbench` - the shared shell infrastructure for the IDE and the ADE.
 *
 * This is a logical module inside the single `haru` frontend package, imported
 * as `../packages/workbench` (no `@/` alias). It is intentionally framework-
 * light: layout presets and persistence are pure data, and only the shell,
 * navigation, layout and status components render React.
 *
 * The barrel stays narrow on purpose. It never exports the `adapters/` entry
 * points, because those reach a surface's graph (the command palette, the
 * project switchers, the surface host) and the ADE boot must not pull the IDE
 * entry in through a shared chunk. Import an adapter from its own file.
 */

export * from './types';

export {
  IDE_LAYOUT,
  IDE_TOOL_PANEL,
  IDE_CHAT_PANEL,
  IDE_TERMINAL_PANEL,
  IDE_EDITOR_MIN_HEIGHT,
  IDE_MAIN_REGION,
  IDE_MAIN_REGION_SPEC,
  IDE_CENTER_REGION,
  IDE_CENTER_REGION_SPEC,
} from './layouts/ide.layout';
export {
  ADE_LAYOUT,
  ADE_WORKSPACE_REGION,
  ADE_CHAT_PANEL,
  ADE_WORKSPACE_PANEL,
  ADE_WORKSPACE_PANEL_SIZE,
} from './layouts/ade.layout';

export {
  createLayoutStorage,
  checkLayoutPayload,
  readAdePanelLayout,
  writeAdePanelLayout,
  reportLayoutDiagnostic,
  sizeInPixels,
  shouldPersistLayout,
  ADE_LAYOUT_STORAGE_KEY,
  ADE_LEGACY_PREFS_KEY,
  LAYOUT_ENVELOPE_MARKER,
  LAYOUT_STORAGE_VERSION,
  type AdePanelLayout,
  type CreateLayoutStorageOptions,
  type LayoutDiagnostic,
  type LayoutDiagnosticReason,
  type LayoutDiagnosticSink,
  type LayoutStorageLike,
  type VersionedLayoutStorage,
} from './persistence/layoutStorage';
export {
  captureWorkspaceSnapshot,
  defaultWorkspaceSnapshot,
  readWorkspaceSnapshot,
  useWorkspaceRestore,
  writeWorkspaceSnapshot,
  WORKSPACE_LEGACY_KEY,
  WORKSPACE_SNAPSHOT_KEY,
  WORKSPACE_SNAPSHOT_MARKER,
  WORKSPACE_SNAPSHOT_VERSION,
  type CaptureWorkspaceInput,
  type ReadWorkspaceOptions,
  type ReadWorkspaceResult,
  type UseWorkspaceRestoreOptions,
  type UseWorkspaceRestoreState,
  type WorkspaceDockState,
  type WorkspaceSnapshot,
  type WorkspaceSnapshotSource,
} from './persistence/workspaceRestore';

export {
  WorkbenchRegistry,
  workbenchRegistry,
  WORKBENCH_INVENTORY,
  countWorkbenchEntries,
  workbenchEntry,
  type PanelDescriptor,
  type SurfaceDescriptor,
  type WorkbenchEntry,
  type WorkbenchEntryCounts,
  type WorkbenchEntryStatus,
} from './registry';

/* Shell */
export { default as WorkbenchShell, type WorkbenchShellProps } from './shell/WorkbenchShell';
export { default as AppTopBar, type AppTopBarProps } from './shell/AppTopBar';
export { default as SurfacePane, type SurfacePaneProps } from './shell/SurfacePane';

/* Navigation */
export {
  default as ActivityBar,
  ActivityBarGroup,
  type ActivityBarItem,
  type ActivityBarGroupProps,
  type ActivityBarProps,
} from './navigation/ActivityBar';
export { default as SidebarFrame, type SidebarFrameProps } from './navigation/SidebarFrame';
export {
  SidebarHeader,
  SidebarSection,
  SidebarItem,
  SidebarFooter,
  type SidebarHeaderProps,
  type SidebarSectionProps,
  type SidebarItemProps,
  type SidebarFooterProps,
} from './navigation/SidebarParts';
export {
  default as NavigationStack,
  useNavigationStack,
  NAVIGATION_STACK_LIMIT,
  type NavigationEntry,
  type NavigationStackProps,
  type NavigationStackState,
} from './navigation/NavigationStack';
export { default as SurfaceSwitch, type SurfaceSwitchProps, type HaruSurface } from './navigation/SurfaceSwitch';

/* Layout */
export {
  SplitPane,
  SplitPanePanel,
  SplitPaneHandle,
  type SplitPaneProps,
  type SplitPanePanelProps,
  type SplitPaneHandleProps,
} from './layout/SplitPane';
export { default as WorkspaceLayout, type WorkspaceLayoutProps } from './layout/WorkspaceLayout';
export { default as TabStrip, type TabStripItem, type TabStripProps } from './layout/TabStrip';
export { default as WorkspaceTab, type WorkspaceTabProps } from './layout/WorkspaceTab';
export { default as DockTabs, type DockTab, type DockTabsProps } from './layout/DockTabs';
export { default as DockPanel, type DockPanelProps } from './layout/DockPanel';
export { default as PanelContainer, type PanelContainerProps } from './layout/PanelContainer';
export { default as PanelActions, type PanelAction, type PanelActionsProps } from './layout/PanelActions';
export {
  default as PanelLauncher,
  type PanelLauncherItem,
  type PanelLauncherProps,
} from './layout/PanelLauncher';

/* Status */
export { default as StatusBar, type StatusBarProps } from './status/StatusBar';
export { default as StatusBarItem, type StatusBarItemProps, type StatusTone } from './status/StatusBarItem';

/* Providers, notifications */
export {
  KeyboardShortcutProvider,
  useKeyboardShortcut,
  useKeyboardShortcuts,
  chordMatches,
  isEditableTarget,
  parseChord,
  type KeyboardShortcut,
  type KeyboardShortcutProviderProps,
  type KeyboardShortcutsApi,
  type ParsedChord,
} from './providers/KeyboardShortcutProvider';
export {
  default as NotificationHost,
  useNotificationQueue,
  type NotificationAction,
  type NotificationHostProps,
  type NotificationItem,
  type NotificationQueue,
  type NotificationTone,
} from './notifications/NotificationHost';
