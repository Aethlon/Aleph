import { invoke } from '../transport';
// NOT migrated to the facade yet: the install-progress listener is pinned by
// lib/lsp/__tests__/installProgressWiring.test.ts, which mocks the raw event
// module and asserts the listener is registered. The transport refuses to
// listen outside Tauri (tauri.test.ts pins that), so moving this call would
// silently no-op in that test. The follow-up is to move the test to the facade
// mock at the same time.
import { listen } from '@tauri-apps/api/event';

export interface LspServerInfo {
  name: string;
  language_id: string;
  command: string;
  args: string[];
  file_extensions: string[];
  initialization_options: unknown | null;
  enabled: boolean;
  builtin: boolean;
  running: boolean;
  server_id: string | null;
  /**
   * Why the last attempt to start this language's server failed, verbatim from
   * the backend's failure path — a missing binary, a process that exited before
   * answering `initialize` (with its stderr), or a crash with its output.
   *
   * `null` when there is nothing to report. Always present rather than omitted,
   * so "has not failed" and "was never asked" cannot be confused: before this
   * field existed a server that could not start was indistinguishable from one
   * that was never started, which is the whole reason the Settings list could not
   * answer "why is this not working?".
   *
   * Deliberately a *last* failure, so it outlives the server it belongs to — the
   * backend evicts a crashed server's entry immediately, and a reason recorded
   * there would vanish before anything could render it.
   */
  last_error: string | null;
  /** Unix epoch milliseconds for `last_error`, or null when unknown. */
  last_error_at: number | null;
  /**
   * Which of the three ways this server got configured: `builtin` (HARU ships
   * it), `user` (`~/.haru/lsp.json`), or `extension` (an installed extension
   * contributed it).
   *
   * `builtin` alone cannot answer that — it is a name lookup against the shipped
   * defaults, so a user's override of a built-in's name still reads as a
   * built-in. `source` is the record, and the pair answers "is `rust-analyzer`
   * mine, HARU's, or an extension's?" from one row.
   */
  source: 'builtin' | 'user' | 'project' | 'extension';
  /** The contributing extension, when `source` is `extension`. */
  extension_id: string | null;
}

export interface LspServerDraft {
  name: string;
  language_id: string;
  command: string;
  args: string[];
  file_extensions: string[];
  initialization_options?: unknown;
  enabled: boolean;
}

export interface LspSaveResult {
  ok: boolean;
  name: string;
}

export interface LspRemoveResult {
  ok: boolean;
  removed: boolean;
}

export interface LspSetEnabledResult {
  ok: boolean;
  name: string;
  enabled: boolean;
}

export interface LspBinaryCheck {
  found: boolean;
  path?: string | null;
}

export async function listLspServers(dir?: string | null): Promise<LspServerInfo[]> {
  return (await invoke<LspServerInfo[] | null>('lsp_list_servers', { dir: dir?.trim() || null })) ?? [];
}

/** Force the backend to re-read the global LSP registry after an external edit. */
export function reloadLspConfig(): Promise<{ ok: boolean; path: string }> {
  return invoke<{ ok: boolean; path: string }>('lsp_reload_config');
}

/** One pasteable report of PATH, Node, managed servers and toolchains. */
export function lspDoctor(): Promise<unknown> {
  return invoke<unknown>('lsp_doctor');
}

export function saveCustomLspServer(config: LspServerDraft): Promise<LspSaveResult> {
  return invoke<LspSaveResult>('lsp_save_custom_server', { config });
}

export function removeCustomLspServer(name: string): Promise<LspRemoveResult> {
  return invoke<LspRemoveResult>('lsp_remove_custom_server', { name });
}

export function setLspEnabled(name: string, enabled: boolean): Promise<LspSetEnabledResult> {
  return invoke<LspSetEnabledResult>('lsp_set_enabled', { name, enabled });
}

export function checkLspBinary(command: string): Promise<LspBinaryCheck> {
  return invoke<LspBinaryCheck>('lsp_check_binary', { command });
}

export interface LspInstallRecipe {
  id: string;
  label: string;
  manager: string;
  command: string[];
  postCheckBinary?: string | null;
  manualInstructions?: string | null;
  estimatedSize?: string | null;
}

export interface LspInstallProgress {
  id: string;
  stage: 'start' | 'output' | 'done' | 'error';
  message: string;
}

export async function lspInstallRecipes(): Promise<LspInstallRecipe[]> {
  return (await invoke<LspInstallRecipe[] | null>('lsp_install_recipes')) ?? [];
}

export function lspInstallServer(id: string): Promise<string> {
  return invoke<string>('lsp_install_server', { id });
}

/**
 * Install a language server into HARU's own npm prefix rather than the user's
 * global one, and resolve to the absolute path of the installed entry point.
 *
 * The backend reports progress on `lsp-install-progress` (`start` / `output` /
 * `done` / `error`), so this promise is not the progress channel — it is the
 * answer: the resolved path on success, the reason on failure.
 */
export function lspInstallPrivate(id: string): Promise<string> {
  return invoke<string>('lsp_install_private', { id });
}

/**
 * Never rejects: a failed `listen` resolves to a no-op.
 *
 * `lspStore` subscribes to this wire from a `void`-ed call with no way to catch
 * a rejection, so a build without the event would have produced an unhandled
 * rejection at startup rather than "no progress to report" — which is the same
 * convention `subscribeLspDownloadStatus` already follows on the other wire.
 */
export async function subscribeLspInstallProgress(
  cb: (p: LspInstallProgress) => void,
): Promise<() => void> {
  try {
    return await listen<LspInstallProgress>('lsp-install-progress', (e) => cb(e.payload));
  } catch {
    return () => {};
  }
}
