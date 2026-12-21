/**
 * Auto-update client.
 *
 * Every call here is an `invoke` of a command that IS registered in
 * `backend/src/lib.rs` (`haru_updater_status`, `haru_check_for_update`,
 * `haru_install_update`, `haru_relaunch`); the actual HTTP + minisign work lives
 * in Rust via `tauri-plugin-updater`. Nothing here talks to `plugin:updater|*`
 * directly - going through the app's own commands is what makes it possible to
 * tell "no update" apart from "this build has no updater configured", which the
 * JS plugin cannot do (an empty pubkey surfaces as a signature failure during
 * download, not at check time).
 *
 * The dev guard is deliberate: `tauri dev` compiles with the pubkey that
 * `backend/tauri.conf.json` ships (empty), so a check there could only ever
 * fail. We short-circuit instead of making the user read a signature error.
 */

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

const DEV_REASON = 'Dev builds ship without an updater public key, so there is nothing to check against.';

export interface UpdaterStatus {
  configured: boolean;
  reason: string | null;
  currentVersion: string;
  endpoint: string | null;
}

export interface UpdateInfo {
  version: string;
  currentVersion: string;
  notes: string;
  date: string | null;
  target: string;
  downloadUrl: string;
  forceUpdate: boolean;
}

export interface DownloadProgress {
  downloaded: number;
  total: number | null;
}

export type UpdateCheckResult =
  | { configured: false; reason: string; update: null }
  | { configured: true; update: UpdateInfo | null };

export const UPDATE_PROGRESS_EVENT = 'haru:update-progress';

/**
 * Whether this build can update at all, and why not if it cannot.
 *
 * Always resolves - a missing or malformed `plugins.updater` block is a state
 * the UI needs to render, not an error.
 */
export async function updaterStatus(): Promise<UpdaterStatus> {
  if (import.meta.env.DEV) {
    return { configured: false, reason: DEV_REASON, currentVersion: '', endpoint: null };
  }
  try {
    return await invoke<UpdaterStatus>('haru_updater_status');
  } catch (e) {
    return {
      configured: false,
      reason: `Updater status unavailable: ${e instanceof Error ? e.message : String(e)}`,
      currentVersion: '',
      endpoint: null,
    };
  }
}

/**
 * Checks for an update. The Rust side parks the pending update in app state, so
 * `installUpdate` does not have to re-check (and cannot install a different
 * release than the one whose notes were shown).
 */
export async function checkForUpdates(): Promise<UpdateCheckResult> {
  if (import.meta.env.DEV) {
    return { configured: false, reason: DEV_REASON, update: null };
  }

  let status: UpdaterStatus;
  try {
    status = await invoke<UpdaterStatus>('haru_updater_status');
  } catch (e) {
    return {
      configured: false,
      reason: `Updater status unavailable: ${e instanceof Error ? e.message : String(e)}`,
      update: null,
    };
  }

  if (!status.configured) {
    return { configured: false, reason: status.reason ?? 'Updates are not configured in this build.', update: null };
  }

  try {
    const update = await invoke<UpdateInfo | null>('haru_check_for_update');
    return { configured: true, update };
  } catch (e) {
    throw e instanceof Error ? e : new Error(String(e));
  }
}

/**
 * Downloads, verifies and installs the update parked by `checkForUpdates`, then
 * relaunches into it.
 *
 * Progress arrives as `haru:update-progress` events rather than a `Channel`
 * argument: `@tauri-apps/api/core` is aliased to the transport shim, which
 * exports only `invoke` and `convertFileSrc` by design.
 */
export async function installUpdate(onProgress?: (progress: DownloadProgress) => void): Promise<void> {
  if (import.meta.env.DEV) {
    throw new Error('Updates cannot be installed from a dev build.');
  }

  let unlisten: UnlistenFn | null = null;
  if (onProgress) {
    unlisten = await listen<DownloadProgress>(UPDATE_PROGRESS_EVENT, (event) => {
      onProgress(event.payload);
    });
  }

  try {
    await invoke('haru_install_update');
  } finally {
    unlisten?.();
  }

  await invoke('haru_relaunch');
}