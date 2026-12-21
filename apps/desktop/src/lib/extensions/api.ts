// Declarative extensions: the frontend's view of `backend/src/extensions.rs`.
//
// Layer 1 only — an extension contributes, it does not execute. The types here
// mirror the backend's wire shapes field for field, so a rename on either side
// is a type error rather than an `undefined` at runtime.

import { invoke } from '@tauri-apps/api/core';

/**
 * What an extension is allowed to contribute.
 *
 * The union rather than `string` on purpose: the backend rejects anything
 * outside this list, so a value that is not here describes a manifest that will
 * not load.
 */
export type ExtensionCapability =
  | 'lsp'
  | 'commands'
  | 'snippets'
  | 'keybindings'
  | 'themes'
  | 'read'
  | 'write'
  | 'shell'
  | 'network'
  | 'mcp';

/** Every capability, in the order the design doc's table lists them. */
export const EXTENSION_CAPABILITIES: readonly ExtensionCapability[] = [
  'lsp',
  'commands',
  'snippets',
  'keybindings',
  'themes',
  'read',
  'write',
  'shell',
  'network',
  'mcp',
];

/**
 * `contributes.languages[]`.
 *
 * `extensions` are written with a leading dot (`.rs`) — that is the form the
 * manifest uses, and the backend normalises to bare extensions when it maps a
 * language onto its LSP config.
 */
export interface ExtensionLanguage {
  id: string;
  extensions: string[];
  aliases?: string[];
}

/** `contributes.lspServers[]`. */
export interface ExtensionLspServer {
  name: string;
  language_id: string;
  command: string;
  args: string[];
  file_extensions: string[];
  initialization_options?: unknown;
}

/** `contributes.commands[]`. */
export interface ExtensionCommand {
  id: string;
  title: string;
}

/** `contributes.snippets[]`. `path` is relative to the extension folder. */
export interface ExtensionSnippet {
  language: string;
  path: string;
}

/** `contributes.keybindings[]`. */
export interface ExtensionKeybinding {
  key: string;
  command: string;
}

/** `extension.json`, as parsed and validated by the backend. */
export interface ExtensionManifest {
  id: string;
  name: string;
  version: string;
  publisher?: string;
  description?: string;
  engines?: { haru?: string };
  activation_events: string[];
  capabilities: ExtensionCapability[];
  contributes: {
    languages: ExtensionLanguage[];
    lsp_servers: ExtensionLspServer[];
    commands: ExtensionCommand[];
    snippets: ExtensionSnippet[];
    keybindings: ExtensionKeybinding[];
  };
}

/**
 * One installed folder under `~/.haru/extensions/`.
 *
 * `folder` is the handle every command takes, not `id`: the design doc's own
 * example puts `acme.rust-lang` in a folder called `my-lang`, and a manifest too
 * broken to have an id still has a folder the user can disable or delete.
 *
 * A broken extension is a record, never an absence — that is what lets the tab
 * say "3 installed, 1 broken" instead of quietly showing two.
 */
export interface ExtensionRecord {
  folder: string;
  path: string;
  valid: boolean;
  /** Why this extension is not loaded, verbatim from the backend. */
  error: string | null;
  /** `null` exactly when `valid` is false. */
  manifest: ExtensionManifest | null;
  enabled: boolean;
}

/** The full listing: every folder, plus the counts and the directory read. */
export interface ExtensionListing {
  root: string;
  extensions: ExtensionRecord[];
  installed: number;
  broken: number;
  /** Set when `~/.haru/extensions.json` could not be parsed. */
  state_error: string | null;
}

/** One contribution, tagged with the extension it came from. */
export interface ExtensionContribution<T> {
  extension_id: string;
  value: T;
}

/** Every contribution from every enabled extension, keyed by kind. */
export interface MergedExtensions {
  languages: Array<ExtensionContribution<ExtensionLanguage>>;
  lsp_servers: Array<ExtensionContribution<ExtensionLspServer>>;
  commands: Array<ExtensionContribution<ExtensionCommand>>;
  snippets: Array<ExtensionContribution<ExtensionSnippet>>;
  keybindings: Array<ExtensionContribution<ExtensionKeybinding>>;
}

export function listExtensions(): Promise<ExtensionListing> {
  return invoke<ExtensionListing>('extensions_list');
}

export function getExtension(id: string): Promise<ExtensionRecord> {
  return invoke<ExtensionRecord>('extensions_get', { id });
}

export function setExtensionEnabled(id: string, enabled: boolean): Promise<ExtensionRecord> {
  return invoke<ExtensionRecord>('extensions_set_enabled', { id, enabled });
}

export function uninstallExtension(id: string): Promise<{ ok: boolean; id: string }> {
  return invoke<{ ok: boolean; id: string }>('extensions_uninstall', { id });
}

export function mergedExtensions(): Promise<MergedExtensions> {
  return invoke<MergedExtensions>('extensions_contributions');
}

/** Human text for an unknown rejection from a Tauri invoke. */
export function extensionErrorText(e: unknown): string {
  if (e instanceof Error) return e.message;
  if (typeof e === 'string') return e;
  return String(e);
}