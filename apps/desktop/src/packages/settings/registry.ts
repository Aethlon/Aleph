// The one settings tab registry.
//
// Navigation, search keywords, the rendered body and the ownership contract all
// come from these entries. Adding a section is a registration - not a new
// branch in the shell and not a second `TABS` array.

import { createElement, lazy, type ComponentType, type ReactNode } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  BugIcon as Bug01Icon,
  CodeIcon,
  DatabaseIcon as Database01Icon,
  GearIcon as Settings02Icon,
  GitBranchIcon,
  GlobeIcon as Globe02Icon,
  KeyIcon as Key01Icon,
  KeyboardIcon,
  PackageIcon as Package01Icon,
  PaletteIcon as ColorsIcon,
  PlugIcon as Plug01Icon,
  PlugsConnectedIcon,
  PuzzlePieceIcon as PuzzleIcon,
  RocketIcon as Rocket01Icon,
  RobotIcon,
  StackIcon as ServerStack01Icon,
  SlidersIcon as SlidersVerticalIcon,
  UserCircleIcon as AiUserIcon,
} from '@phosphor-icons/react';
import type { AppSlice } from '../../store';
import {
  HIDDEN_SETTINGS_TABS,
  SETTINGS_TAB_GROUPS,
  SETTINGS_TAB_KEYWORDS,
  type SettingsTabGroupId,
  type SettingsTabId,
} from './settingsNav';
import type { SettingsOwnership } from './settingsOwnership';

type TabIcon = typeof Settings02Icon;

const ProfileTab = lazy(() => import('../../components/settings/tabs/ProfileTab'));
const GeneralTab = lazy(() => import('../../components/settings/tabs/GeneralTab'));
const ProvidersTab = lazy(() => import('../../components/settings/tabs/ProvidersTab'));
const AppearanceTab = lazy(() => import('../../components/settings/tabs/AppearanceTab'));
const EditorTab = lazy(() => import('../../components/settings/tabs/EditorTab'));
const KeyboardTab = lazy(() => import('../../components/settings/tabs/KeyboardTab'));
const SkillsTab = lazy(() => import('../../components/settings/tabs/SkillsTab'));
const ExtensionsTab = lazy(() => import('../../components/settings/tabs/ExtensionsTab'));
const McpTab = lazy(() => import('../../components/settings/tabs/McpTab'));
const ConnectorsTab = lazy(() => import('../../components/settings/tabs/ConnectorsTab'));
const ServersTab = lazy(() => import('../../components/settings/tabs/ServersTab'));
const EnvTab = lazy(() => import('../../components/settings/tabs/EnvTab'));
const SourceControlTab = lazy(() => import('../../components/settings/tabs/SourceControlTab'));
const LanguageServersTab = lazy(() => import('../../components/settings/tabs/LanguageServersTab'));
const AgentTab = lazy(() => import('../../components/settings/tabs/AgentTab'));
const CrewTab = lazy(() => import('../../components/settings/tabs/CrewTab'));
const RemoteTab = lazy(() => import('../../components/settings/tabs/RemoteTab'));
const ProjectTab = lazy(() => import('../../components/settings/tabs/ProjectTab'));
const StorageTab = lazy(() => import('../../components/settings/tabs/StorageTab'));
const DiagnosticsTab = lazy(() => import('../../components/settings/tabs/DiagnosticsTab'));

/** Props the shell can give a tab body. */
export interface SettingsTabRenderProps {
  setProfile: (profile: Partial<AppSlice['profile']>) => void;
}

export interface SettingsTabEntry {
  id: SettingsTabId;
  label: string;
  group: SettingsTabGroupId;
  icon: TabIcon;
  keywords: readonly string[];
  hidden: boolean;
  /** Where the body lives today, relative to `frontend/src`. */
  file: string;
  status: PackageEntryStatus;
  ownership: SettingsOwnership;
  render: (props: SettingsTabRenderProps) => ReactNode;
}

function groupFor(id: SettingsTabId): SettingsTabGroupId {
  const group = SETTINGS_TAB_GROUPS.find((candidate) => candidate.tabs.includes(id));
  if (!group) throw new Error(`settings tab ${id} has no navigation group`);
  return group.id;
}

function entry(
  id: SettingsTabId,
  label: string,
  icon: TabIcon,
  file: string,
  ownership: SettingsOwnership,
  render: (props: SettingsTabRenderProps) => ReactNode,
): SettingsTabEntry {
  return {
    id,
    label,
    group: groupFor(id),
    icon,
    keywords: SETTINGS_TAB_KEYWORDS[id],
    hidden: HIDDEN_SETTINGS_TABS.has(id),
    file,
    status: 'stays',
    ownership,
    render,
  };
}

/**
 * Every settings section. The order here is the order the shell renders when
 * the nav groups are flattened; groups own the visible structure.
 */
export const SETTINGS_TABS: readonly SettingsTabEntry[] = [
  entry('profile', 'Profile', AiUserIcon, 'components/settings/tabs/ProfileTab.tsx', {
    scope: 'global',
    owner: 'credential-store',
    keys: ['aleph_user'],
    note: 'Reads the verified Aleph session in memory and opens account links; never persists tokens.',
  }, () => createElement(ProfileTab)),
  entry('general', 'General', SlidersVerticalIcon, 'components/settings/tabs/GeneralTab.tsx', {
    scope: 'global',
    owner: 'ui-store',
    keys: ['appZoom', 'shortcuts'],
    note: 'Window zoom and the keymap are app-wide presentation preferences.',
  }, () => createElement(GeneralTab)),
  entry('providers', 'Providers', AiUserIcon, 'components/settings/tabs/ProvidersTab.tsx', {
    scope: 'global',
    owner: 'credential-store',
    keys: ['provider_config', 'api_keys'],
    note: 'Keys live in the OS credential store; only the selected model is written to the profile.',
  }, ({ setProfile }) => createElement(ProvidersTab, { setProfile })),
  entry('appearance', 'Appearance', ColorsIcon, 'components/settings/tabs/AppearanceTab.tsx', {
    scope: 'global',
    owner: 'ui-store',
    keys: ['theme', 'themeMode', 'fontSize'],
  }, () => createElement(AppearanceTab)),
  entry('editor', 'Editor', CodeIcon, 'components/settings/tabs/EditorTab.tsx', {
    scope: 'global',
    owner: 'editor-settings',
    keys: ['fontSize', 'lineHeight', 'tabSize', 'wordWrap', 'minimap', 'stickyScroll'],
  }, () => createElement(EditorTab)),
  entry('keyboard', 'Keyboard', KeyboardIcon, 'components/settings/tabs/KeyboardTab.tsx', {
    scope: 'global',
    owner: 'ui-store',
    keys: ['shortcuts'],
  }, () => createElement(KeyboardTab)),
  entry('skills', 'Skills', PuzzleIcon, 'components/settings/tabs/SkillsTab.tsx', {
    scope: 'project',
    owner: 'agent-config',
    note: 'Skills are instructions the harness loads per project.',
  }, () => createElement(SkillsTab)),
  entry('extensions', 'Extensions', Package01Icon, 'components/settings/tabs/ExtensionsTab.tsx', {
    scope: 'machine',
    owner: 'extension-host',
    note: 'Installed extensions and their capabilities are per machine.',
  }, () => createElement(ExtensionsTab)),
  entry('mcp', 'MCP', Plug01Icon, 'components/settings/tabs/McpTab.tsx', {
    scope: 'project',
    owner: 'haru-config',
    keys: ['mcp_servers'],
  }, () => createElement(McpTab)),
  entry('connectors', 'Connectors', PlugsConnectedIcon, 'components/settings/tabs/ConnectorsTab.tsx', {
    scope: 'global',
    owner: 'backend',
    keys: ['connectors'],
    note: 'Connector definitions and call logs live in the Rust connector service; secret values are encrypted with the app key and never returned to the webview.',
  }, () => createElement(ConnectorsTab)),
  entry('secrets', 'Servers', ServerStack01Icon, 'components/settings/tabs/ServersTab.tsx', {
    scope: 'machine',
    owner: 'credential-store',
    keys: ['remote_servers', 'remote_credentials'],
    note: 'SSH profiles are metadata; passwords and keys are encrypted with the app key.',
  }, () => createElement(ServersTab)),
  entry('env', 'Secrets', Key01Icon, 'components/settings/tabs/EnvTab.tsx', {
    scope: 'project',
    owner: 'credential-store',
    keys: ['project_env'],
  }, () => createElement(EnvTab)),
  entry('scm', 'Source Control', GitBranchIcon, 'components/settings/tabs/SourceControlTab.tsx', {
    scope: 'global',
    owner: 'credential-store',
    keys: ['git_accounts', 'gitlens'],
  }, () => createElement(SourceControlTab)),
  entry('lsp', 'LSP & Language Servers', ServerStack01Icon, 'components/settings/tabs/LanguageServersTab.tsx', {
    scope: 'machine',
    owner: 'lsp-manager',
    note: 'Language servers are installed per machine; the Rust manager owns their lifecycle.',
  }, () => createElement(LanguageServersTab)),
  entry('agent', 'Crew roles', Rocket01Icon, 'components/settings/tabs/AgentTab.tsx', {
    scope: 'global',
    owner: 'agent-config',
    keys: ['persona_models', 'permissions'],
  }, () => createElement(AgentTab)),
  entry('crew', 'Crew server', RobotIcon, 'components/settings/tabs/CrewTab.tsx', {
    scope: 'global',
    owner: 'credential-store',
    keys: ['crew.server.base_url', 'crew.server.api_token'],
    note: 'The server address is plain config; the bearer token is encrypted with the app key and never returned to the webview.',
  }, () => createElement(CrewTab)),
  entry('remote', 'Remote', Globe02Icon, 'components/settings/tabs/RemoteTab.tsx', {
    scope: 'machine',
    owner: 'remote-pairing',
    keys: ['pairing_tokens'],
  }, () => createElement(RemoteTab)),
  entry('project', 'Project Settings', Settings02Icon, 'components/settings/tabs/ProjectTab.tsx', {
    scope: 'project',
    owner: 'indexer',
    keys: ['ignore_patterns', 'project_root'],
  }, () => createElement(ProjectTab)),
  entry('storage', 'Storage', Database01Icon, 'components/settings/tabs/StorageTab.tsx', {
    scope: 'machine',
    owner: 'storage',
    keys: ['retention', 'cache'],
  }, () => createElement(StorageTab)),
  entry('diagnostics', 'Diagnostics', Bug01Icon, 'components/settings/tabs/DiagnosticsTab.tsx', {
    scope: 'machine',
    owner: 'diagnostics',
    note: 'Read-only logs, versions and platform details.',
  }, () => createElement(DiagnosticsTab)),
];

const TAB_BY_ID = new Map(SETTINGS_TABS.map((tab) => [tab.id, tab]));

export function settingsTab(id: SettingsTabId): SettingsTabEntry {
  const tab = TAB_BY_ID.get(id);
  if (!tab) throw new Error(`unknown settings tab: ${id}`);
  return tab;
}

/** Visible navigation entries (hidden bodies stay registered). */
export function visibleSettingsTabs(): SettingsTabEntry[] {
  return SETTINGS_TABS.filter((tab) => !tab.hidden);
}

/** Entries for one nav group, in group order. */
export function settingsTabsInGroup(group: SettingsTabGroupId): SettingsTabEntry[] {
  const nav = SETTINGS_TAB_GROUPS.find((candidate) => candidate.id === group);
  if (!nav) return [];
  return nav.tabs
    .map((id) => TAB_BY_ID.get(id))
    .filter((tab): tab is SettingsTabEntry => tab !== undefined && !tab.hidden);
}

// -- Package inventory -------------------------------------------------------
// Canonical name -> file -> status, per the extraction contract.

export type PackageEntryStatus = 'moved' | 'stays' | 'shim' | 'missing';

export interface PackageRegistryEntry {
  name: string;
  file: string;
  status: PackageEntryStatus;
  note?: string;
}

export const SETTINGS_PACKAGE_REGISTRY: readonly PackageRegistryEntry[] = [
  { name: 'SettingsShell', file: 'packages/settings/SettingsShell.tsx', status: 'moved' },
  { name: 'SettingsSidebar', file: 'packages/settings/SettingsSidebar.tsx', status: 'moved' },
  { name: 'SettingsSearch', file: 'packages/settings/SettingsSearch.tsx', status: 'moved' },
  { name: 'SettingsPage', file: 'packages/settings/SettingsPage.tsx', status: 'moved' },
  { name: 'SettingsTabRegistry', file: 'packages/settings/registry.ts', status: 'moved' },
  { name: 'settingsNav', file: 'packages/settings/settingsNav.ts', status: 'moved' },
  { name: 'settings shared kit', file: 'packages/settings/shared.tsx', status: 'moved' },
  { name: 'ownership contract', file: 'packages/settings/settingsOwnership.ts', status: 'moved' },
  { name: 'tab bodies', file: 'components/settings/tabs/*', status: 'stays', note: 'Registered behind registry entries.' },
  { name: 'SettingsOverlay legacy path', file: 'components/settings/SettingsOverlay.tsx', status: 'shim' },
  { name: 'settingsNav legacy path', file: 'components/settings/settingsNav.ts', status: 'shim' },
  { name: 'shared legacy path', file: 'components/settings/shared.tsx', status: 'shim' },
  { name: 'settings CSS', file: 'components/settings/settings.css', status: 'stays' },
];

export function settingsRegistryEntry(name: string): PackageRegistryEntry | undefined {
  return SETTINGS_PACKAGE_REGISTRY.find((candidate) => candidate.name === name);
}

// Keep the icon import meaningful for the type above without a second module.
export type SettingsTabIcon = ComponentType<Parameters<typeof PhosphorIcon>[0]>;
