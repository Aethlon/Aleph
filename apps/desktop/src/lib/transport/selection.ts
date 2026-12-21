/**
 * Picks the transport implementation, once, lazily.
 *
 * Import safety is the whole constraint here. This module is reachable from
 * `@tauri-apps/api/core`'s alias target, which is reachable from 68 files, so
 * anything that runs at import time runs 68 times over - including inside 30
 * test files that mock the specifier. So: no top-level construction, no
 * `window` access, no `localStorage` read, no `throw`. The first `getTransport()`
 * builds, and every failure mode is a rejected promise from a method.
 */

import { createCloudTransport } from './cloud';
import { createDaemonTransport } from './daemon';
import { createTauriTransport } from './tauri';
import type { HaruTransport, TransportId } from './types';

export const TRANSPORT_ENV_VAR = 'VITE_HARU_TRANSPORT';

/** Unknown values fall back to Tauri rather than throwing: a typo in a `.env`
 *  must not take the app down at boot, and Tauri is the only one that works
 *  in a desktop build regardless. */
export function resolveTransportId(env: Record<string, unknown> = import.meta.env): TransportId {
  const raw = String(env?.[TRANSPORT_ENV_VAR] ?? '').trim().toLowerCase();
  if (raw === 'daemon' || raw === 'daemon-ipc') return 'daemon-ipc';
  if (raw === 'cloud' || raw === 'cloud-http') return 'cloud';
  if (raw === 'mock') return 'mock';
  return 'tauri-inproc';
}

export function createTransport(id: TransportId): HaruTransport {
  switch (id) {
    case 'daemon-ipc':
      return createDaemonTransport();
    case 'cloud':
      return createCloudTransport();
    case 'mock':
      return createMockTransport();
    default:
      return createTauriTransport();
  }
}

let current: HaruTransport | null = null;

/**
 * The active transport, constructed on first use.
 *
 * Never returns null and never throws: a caller in a browser with no Tauri
 * still gets a `tauri-inproc` transport whose `isAvailable()` is false and
 * whose methods reject with a typed error, which is the same contract the
 * three existing `__TAURI_INTERNALS__` probes already assume.
 */
export function getTransport(): HaruTransport {
  if (!current) current = createTransport(resolveTransportId());
  return current;
}

/**
 * Override the active transport, or pass `null` to fall back to the
 * environment on the next `getTransport()`.
 *
 * Exists for tests and for a future runtime switch (the launcher probing
 * whether a daemon is running before the UI commits to it). A caller that
 * switched transports mid-session is responsible for re-establishing its own
 * subscriptions - `listen` does not replay.
 */
export function setTransport(next: HaruTransport | TransportId | null): void {
  current = next === null ? null : typeof next === 'string' ? createTransport(next) : next;
}

/**
 * A no-op transport that records calls. Exists so a future codemod can point
 * the app at it to trace every command in a session; it is never selected
 * automatically, because a transport that answers `null` to 301 commands is
 * indistinguishable from a working one at the call site.
 */
export interface MockTransport extends HaruTransport {
  /** Every `invoke` seen, in order. Empty until something calls one. */
  readonly calls: ReadonlyArray<{ cmd: string; args?: Record<string, unknown> }>;
}

function createMockTransport(): MockTransport {
  const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
  const transport: MockTransport = {
    id: 'mock',
    calls,
    capabilities: {
      windowControl: false,
      windowCreation: false,
      dialog: false,
      pluginPassthrough: true,
    },
    isAvailable: () => true,
    async invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
      calls.push({ cmd, args });
      return null as T;
    },
    async listen<T>(_busName: string, _cb: (payload: T) => void): Promise<() => void> {
      return () => {};
    },
    async emitTo<T>(_label: string, _busName: string, _payload: T): Promise<void> {
      // No windows.
    },
    async sandboxRoot(): Promise<string | null> {
      return null;
    },
  };
  return transport;
}
