import { emit, listen } from '@tauri-apps/api/event';

/**
 * Cross-window sign-out signal.
 *
 * Only a non-sensitive "signed out" ping travels between windows; no identity,
 * token or password is ever persisted or broadcast. Tauri's app-wide `emit`
 * reaches every webview, and `BroadcastChannel` covers plain browser tabs.
 */
export const ALEPH_AUTH_SIGNED_OUT_EVENT = 'haru-xw:aleph-auth-signed-out';

/**
 * In-window sign-out request (e.g. the rail account menu's "Sign out").
 * The mounted auth gate listens for this and performs the real sign-out:
 * clears the workspace, calls native sign-out, broadcasts to other windows
 * and returns to the sign-in screen.
 */
export const ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT = 'haru:aleph-auth-sign-out-request';

export function requestSignOut(): void {
  if (typeof window === 'undefined') return;
  try {
    window.dispatchEvent(new Event(ALEPH_AUTH_SIGN_OUT_REQUEST_EVENT));
  } catch {
    /* ignore */
  }
}

const CHANNEL_NAME = 'haru:aleph-auth';

interface SignedOutPing {
  source: string;
  ts: number;
}

function windowInstanceId(): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return crypto.randomUUID();
    }
  } catch {
    /* fall through */
  }
  return `${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

const WINDOW_INSTANCE_ID = windowInstanceId();

function openChannel(): BroadcastChannel | null {
  try {
    if (typeof window !== 'undefined' && typeof BroadcastChannel !== 'undefined') {
      return new BroadcastChannel(CHANNEL_NAME);
    }
  } catch {
    /* BroadcastChannel unavailable */
  }
  return null;
}

/** Tell every other window that this window signed out. */
export function broadcastSignOut(): void {
  const ping: SignedOutPing = { source: WINDOW_INSTANCE_ID, ts: Date.now() };
  try {
    void emit<SignedOutPing>(ALEPH_AUTH_SIGNED_OUT_EVENT, ping).catch(() => {});
  } catch {
    /* not running under Tauri */
  }
  const channel = openChannel();
  if (channel) {
    try {
      channel.postMessage(ping);
    } catch {
      /* channel closed/unavailable */
    }
    // Let the queued message leave before disconnecting the fallback channel.
    window.setTimeout(() => {
      try {
        channel.close();
      } catch {
        /* ignore */
      }
    }, 0);
  }
}

/**
 * Subscribe to sign-out pings from other windows. Returns an unsubscribe
 * function; ignores this window's own ping and never throws.
 */
export function subscribeSignOut(onSignOut: () => void): () => void {
  let disposed = false;
  let unlisten: (() => void) | null = null;
  const channel = openChannel();

  const handle = (payload: unknown): void => {
    if (disposed) return;
    if (
      payload &&
      typeof payload === 'object' &&
      (payload as { source?: unknown }).source === WINDOW_INSTANCE_ID
    ) {
      return;
    }
    onSignOut();
  };

  void listen<SignedOutPing>(ALEPH_AUTH_SIGNED_OUT_EVENT, (event) => handle(event.payload))
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => {
      /* listener unavailable outside Tauri */
    });

  if (channel) {
    channel.onmessage = (event) => handle(event.data);
  }

  return () => {
    disposed = true;
    if (unlisten) {
      try {
        unlisten();
      } catch {
        /* ignore */
      }
      unlisten = null;
    }
    if (channel) {
      try {
        channel.onmessage = null;
        channel.close();
      } catch {
        /* ignore */
      }
    }
  };
}
