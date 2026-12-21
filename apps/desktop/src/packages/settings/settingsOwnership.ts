// Settings ownership contract.
//
// Every settings section declares two things: the scope its values apply to and
// the single system that persists them. A section without both is a bug the
// registry test catches - "it saved somewhere" is not an owner.

/** Where a setting's value applies. */
export type SettingsScope =
  | 'global' // one value for the whole app, every project
  | 'project' // follows the open project
  | 'workspace' // follows a workspace/worktree
  | 'machine' // this computer (servers, LSP installs, storage)
  | 'session'; // only while a run/session is alive

/** The one system responsible for persisting a setting. */
export type SettingsPersistenceOwner =
  | 'ui-store' // haru-storage Zustand blob (theme, zoom, shortcuts)
  | 'editor-settings' // lib/editor/editorSettings
  | 'haru-config' // ~/.haru config files
  | 'backend' // Rust-owned project/global config
  | 'credential-store' // OS credential store / encrypted app key
  | 'extension-host' // extension manifests and their install state
  | 'lsp-manager' // Rust LSP install/process registry
  | 'agent-config' // harness agent/persona configuration
  | 'session-store' // harness session/thread database
  | 'indexer' // project indexing state
  | 'remote-pairing' // remote server profiles and pairing tokens
  | 'storage' // local database, logs, caches
  | 'diagnostics'; // read-only runtime/log surfaces

export interface SettingsOwnership {
  scope: SettingsScope;
  owner: SettingsPersistenceOwner;
  /** Optional finer-grained keys this section writes. */
  keys?: readonly string[];
  /** Why the scope/owner pairing looks the way it does, when it is surprising. */
  note?: string;
}

/** True when the contract is complete enough to render the section. */
export function isCompleteOwnership(
  ownership: Partial<SettingsOwnership> | undefined,
): ownership is SettingsOwnership {
  return Boolean(ownership?.scope && ownership?.owner);
}
