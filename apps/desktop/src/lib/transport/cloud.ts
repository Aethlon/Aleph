/**
 * CloudTransport: Aleph Mode B transport over the trusted Aleph dashboard.
 *
 * The webview never stores or reads an Aleph access token and never talks to a
 * configurable origin. Every command goes through the native `aleph_cloud_*`
 * bridge (`src-tauri/src/aleph_cloud.rs`), which takes the session token from
 * native memory, targets the fixed dashboard origin, and allows only the routes
 * listed below. The event stream is opened natively with the bearer header and
 * forwarded over `haru:aleph-cloud-event`, so the token never appears in a URL.
 */

import { listen as tauriListen } from '@tauri-apps/api/event';
import {
  TransportCapabilityError,
  TransportError,
  TransportUnavailableError,
  type HaruTransport,
  type TransportCapabilities,
  type TransportId,
} from './types';

const CLOUD_EVENT_NAME = 'haru:aleph-cloud-event';

/** The same closed route allowlist the native bridge enforces. */
const ALLOWED_COMMANDS = new Set([
  'thread_list',
  'thread_get',
  'thread_create',
  'thread_message_send',
  'run_cancel',
  'approval_decide',
  'bot_list',
  'cloud_status',
  'automation_list',
  'automation_create',
  'automation_update',
  'automation_run',
  'automation_delete',
  'evo_telemetry_batch',
  'evo_outcome_submit',
  'evo_strategies_fetch',
  'evo_manifest_fetch',
  'evo_feedback_submit',
  'evo_telemetry_delete',
]);

const ALLOWED_EVENT_BUSES = new Set(['run.event']);

interface TauriInternals {
  invoke(cmd: string, args?: Record<string, unknown>): Promise<unknown>;
}

interface CloudEventEnvelope {
  subscriptionId?: string;
  event?: string;
  data?: unknown;
}

function internals(): TauriInternals | null {
  if (typeof window === 'undefined') return null;
  const found = (window as unknown as { __TAURI_INTERNALS__?: TauriInternals }).__TAURI_INTERNALS__;
  return found && typeof found.invoke === 'function' ? found : null;
}

async function nativeInvoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  const tauri = internals();
  if (!tauri) {
    throw new TransportUnavailableError(
      'cloud',
      'the native Aleph cloud bridge is only available in the desktop app',
    );
  }
  return tauri.invoke(cmd, args) as Promise<T>;
}

function errorMessage(cause: unknown): string {
  if (cause instanceof Error) return cause.message;
  if (typeof cause === 'string') return cause;
  return 'Cloud request failed.';
}

function newSubscriptionId(): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return `cloud-${crypto.randomUUID()}`;
    }
  } catch {
    /* fall through to the non-crypto id */
  }
  return `cloud-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`;
}

function createCloudTransport(): HaruTransport {
  const capabilities: TransportCapabilities = {
    windowControl: false,
    windowCreation: false,
    dialog: false,
    pluginPassthrough: false,
  };

  return {
    id: 'cloud' as TransportId,
    capabilities,
    isAvailable() {
      return internals() !== null;
    },
    async invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
      if (cmd.startsWith('plugin:')) {
        throw new TransportCapabilityError('cloud', 'pluginPassthrough');
      }
      if (!ALLOWED_COMMANDS.has(cmd)) {
        throw new TransportCapabilityError('cloud', cmd);
      }
      if (!internals()) {
        throw new TransportUnavailableError(
          'cloud',
          'the native Aleph cloud bridge is only available in the desktop app',
        );
      }
      try {
        return await nativeInvoke<T>('aleph_cloud_request', { command: cmd, args });
      } catch (cause) {
        if (cause instanceof TransportError) throw cause;
        throw new TransportError('cloud', errorMessage(cause));
      }
    },
    async listen<T>(busName: string, cb: (payload: T) => void): Promise<() => void> {
      if (!ALLOWED_EVENT_BUSES.has(busName)) {
        throw new TransportCapabilityError('cloud', `event:${busName}`);
      }
      if (!internals()) {
        throw new TransportUnavailableError(
          'cloud',
          'the native Aleph cloud bridge is only available in the desktop app',
        );
      }

      const subscriptionId = newSubscriptionId();
      const unlistenTauri = await tauriListen<CloudEventEnvelope>(CLOUD_EVENT_NAME, (event) => {
        const envelope = event?.payload;
        if (!envelope || envelope.subscriptionId !== subscriptionId) return;
        if (envelope.event !== busName && envelope.event !== 'message') return;
        cb(envelope.data as T);
      });

      try {
        await nativeInvoke<void>('aleph_cloud_events_start', { bus: busName, subscriptionId });
      } catch (cause) {
        unlistenTauri();
        if (cause instanceof TransportError) throw cause;
        throw new TransportError('cloud', errorMessage(cause));
      }

      let stopped = false;
      return () => {
        if (stopped) return;
        stopped = true;
        void nativeInvoke<void>('aleph_cloud_events_stop', { subscriptionId }).catch(() => {});
        unlistenTauri();
      };
    },
    async emitTo<T>(_label: string, _busName: string, _payload: T): Promise<void> {
      throw new TransportCapabilityError('cloud', 'windowCreation');
    },
    async sandboxRoot(): Promise<string | null> {
      return null;
    },
  };
}

export { createCloudTransport };
