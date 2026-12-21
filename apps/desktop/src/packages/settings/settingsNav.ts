// Cross-component handle for "open Settings on a specific tab".
//
// The `haru:open-settings` event is handled by AppShell, which owns the
// show/hide state and forwards no detail, so a request raised before the
// overlay mounts would be lost. Parking the request here lets the palette (or
// any caller) express the intent once and have SettingsShell consume it on
// mount.
import { useEffect, useState } from 'react';

export type SettingsTabId =
  | 'profile'
  | 'general'
  | 'providers'
  | 'appearance'
  | 'editor'
  | 'keyboard'
  | 'skills'
  | 'extensions'
  | 'mcp'
  | 'connectors'
  | 'secrets'
  | 'env'
  | 'scm'
  | 'lsp'
  | 'agent'
  | 'crew'
  | 'remote'
  | 'project'
  | 'storage'
  | 'diagnostics';

/**
 * Every section id, in navigation order.
 *
 * The union above is a type; this array is the runtime list the registry test
 * iterates. Keep them in sync - the test compares the registry against it.
 */
export const SETTINGS_TAB_IDS: readonly SettingsTabId[] = [
  'profile',
  'general',
  'providers',
  'appearance',
  'editor',
  'keyboard',
  'skills',
  'extensions',
  'mcp',
  'connectors',
  'secrets',
  'env',
  'scm',
  'lsp',
  'agent',
  'crew',
  'remote',
  'project',
  'storage',
  'diagnostics',
];

export type SettingsTabGroupId = 'everyday' | 'ai' | 'workspace' | 'system';

/**
 * Sections temporarily hidden from navigation without removing the feature.
 * The bodies stay compiled and a direct `requestSettingsTab('extensions')`
 * still resolves, so restoring an entry is a one-line change.
 */
export const HIDDEN_SETTINGS_TABS: ReadonlySet<SettingsTabId> = new Set(['extensions']);

/**
 * Navigation grouped by the job the person is trying to do, not by
 * implementation. Every tab belongs to exactly one group; the test asserts
 * that so a new section cannot silently fall out of the nav.
 */
export const SETTINGS_TAB_GROUPS: readonly {
  id: SettingsTabGroupId;
  label: string;
  tabs: readonly SettingsTabId[];
}[] = [
  { id: 'everyday', label: 'Everyday', tabs: ['profile', 'general', 'appearance', 'editor', 'keyboard'] },
  { id: 'ai', label: 'AI & automation', tabs: ['providers', 'agent', 'crew', 'skills', 'extensions', 'mcp', 'connectors'] },
  { id: 'workspace', label: 'Workspace', tabs: ['project', 'scm', 'lsp', 'secrets', 'env'] },
  { id: 'system', label: 'System', tabs: ['storage', 'remote', 'diagnostics'] },
];

let pendingTab: SettingsTabId | null = null;
const listeners = new Set<(tab: SettingsTabId) => void>();

/**
 * What each tab is FOR, in the words a user would search for.
 *
 * Ten tabs of settings is more than anyone remembers, and the label alone
 * ("Project Settings") does not tell you that the thing you want lives there.
 * The filter is tab-level: it narrows the navigation to the tabs that hold a
 * match, so it can never claim a control the tab does not have.
 */
export const SETTINGS_TAB_KEYWORDS: Record<SettingsTabId, readonly string[]> = {
  profile: ['profile', 'account', 'user', 'aleph', 'dashboard', 'remote view', 'sign out', 'signout'],
  general: ['zoom', 'window', 'shortcut', 'keyboard', 'keys'],
  providers: ['api key', 'provider', 'model', 'endpoint', 'openai', 'anthropic', 'gemini', 'deepseek', 'failover', 'connection'],
  appearance: ['theme', 'dark', 'light', 'colour', 'color', 'font', 'text size', 'typography', 'terminal font'],
  editor: ['monaco', 'code', 'font size', 'line height', 'tab size', 'word wrap', 'minimap', 'sticky', 'bracket', 'inlay', 'format on save', 'blame', 'zoom', 'whitespace', 'preview', 'vim'],
  keyboard: ['shortcut', 'shortcuts', 'keybinding', 'key bindings', 'keys', 'chord', 'hotkey', 'keyboard'],
  skills: ['skill', 'instructions', 'prompt'],
  extensions: ['extension', 'plugin', 'add-on', 'addon', 'manifest', 'publisher', 'capability', 'uninstall', 'install'],
  mcp: ['mcp', 'tool', 'tools', 'server'],
  connectors: ['connector', 'connectors', 'integration', 'integrations', 'github', 'linear', 'notion', 'slack', 'email', 'sms', 'webhook', 'webhooks', 'composio', 'http', 'api'],
  secrets: ['ssh', 'server', 'servers', 'vm', 'host', 'remote', 'private key', 'password', 'credential', 'jump host', 'sftp', 'forward'],
  env: ['secret', 'secrets', 'env', '.env', '.env.example', 'environment', 'key', 'keys', 'project env', 'variables', 'vault', 'token', 'api key'],
  scm: ['git', 'source control', 'github', 'origin', 'vanta origin', 'ssh', 'oauth', 'pat', 'pull request', 'gitlens', 'commit', 'repositories'],
  lsp: ['language server', 'lsp', 'install', 'typescript', 'rust analyzer', 'diagnostics'],
  agent: ['persona', 'delegated', 'delegate', 'planner', 'coder', 'verifier', 'reviewer', 'research', 'researcher', 'daemon', 'permission', 'rule', 'connection test', 'instructions', 'sub-agent', 'prompt'],
  crew: ['crew', 'bot', 'bots', 'agent', 'agents', 'headless', 'trigger', 'triggers', 'haru server', 'server', 'token', 'base url', 'sse', 'events'],
  remote: ['remote', 'server', 'pair', 'device', 'mobile', 'phone', 'tunnel', 'daemon', 'http', 'sse', 'api'],
  project: ['project', 'index', 'indexer', 'ignore', 'gitignore', 'root directory'],
  storage: ['storage', 'disk', 'space', 'cleanup', 'clean up', 'retention', 'logs', 'cache', 'database size', 'session history', 'free space'],
  diagnostics: ['log', 'logs', 'error', 'crash', 'bundle', 'version', 'platform', 'uptime'],
};

/** Tabs whose label or keywords contain `query` (empty query matches all). */
export function filterSettingsTabs<T extends { id: SettingsTabId; label: string }>(
  tabs: readonly T[],
  query: string,
): T[] {
  const q = query.trim().toLowerCase();
  if (!q) return [...tabs];
  return tabs.filter(
    (t) =>
      t.label.toLowerCase().includes(q) ||
      SETTINGS_TAB_KEYWORDS[t.id].some((k) => k.includes(q)),
  );
}

/** Ask the settings overlay to open on `tab` (applies whether or not it is up). */
export function requestSettingsTab(tab: SettingsTabId): void {
  pendingTab = tab;
  for (const listener of listeners) listener(tab);
}

/** Consume a parked request, or fall back to `fallback`. */
export function takePendingSettingsTab(fallback: SettingsTabId): SettingsTabId {
  const next = pendingTab ?? fallback;
  pendingTab = null;
  return next;
}

/** Current tab, kept in sync with `requestSettingsTab` while the overlay is up. */
export function useRequestedSettingsTab(
  fallback: SettingsTabId,
): [SettingsTabId, (tab: SettingsTabId) => void] {
  // Read the parked request without consuming it. React (StrictMode in
  // development) invokes state initializers twice; a take() here would clear
  // pendingTab on the first call and the second call would fall back to
  // 'general', so clicking a shortcut like Appearance or Providers always
  // opened the default tab. The effect consumes it once after mount.
  const [tab, setTab] = useState<SettingsTabId>(() => pendingTab ?? fallback);
  useEffect(() => {
    if (pendingTab !== null) {
      const next = pendingTab;
      pendingTab = null;
      setTab(next);
    }
    const listener = (next: SettingsTabId) => {
      pendingTab = null;
      setTab(next);
    };
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }, []);
  return [tab, setTab];
}
