/**
 * Native Aleph account auth boundary for the desktop renderer.
 *
 * These three commands are intentionally invoked through Tauri's native
 * `__TAURI_INTERNALS__.invoke`, NOT through `lib/transport` / the shimmed
 * `@tauri-apps/api/core`: the transport can be pointed at a remote control
 * plane, and a password must never leave this machine for that path.
 *
 * The frontend holds the returned identity in memory only. It never persists
 * a session, token, email or password, and never logs any of them.
 */

export interface AlephAuthUser {
  userId: string;
  email: string | null;
}

interface TauriInternals {
  invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
}

function nativeInvoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (typeof window === 'undefined') {
    return Promise.reject(new Error('Native Aleph sign-in is unavailable in this window.'));
  }
  const internals = (window as unknown as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  if (!internals || typeof internals.invoke !== 'function') {
    return Promise.reject(new Error('Native Aleph sign-in is unavailable in this window.'));
  }
  try {
    return Promise.resolve(internals.invoke(cmd, args) as Promise<T>);
  } catch (error) {
    return Promise.reject(error);
  }
}

/**
 * Parse the strict `{ userId: string | null, email: string | null }` contract.
 * A malformed payload is an error, never an authenticated user.
 */
export function parseAlephAuthUser(raw: unknown): AlephAuthUser | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new Error('Aleph returned an invalid account response.');
  }
  const record = raw as Record<string, unknown>;
  if (!Object.prototype.hasOwnProperty.call(record, 'userId')) {
    throw new Error('Aleph returned an invalid account response.');
  }
  const rawUserId = record.userId;
  if (rawUserId !== null && typeof rawUserId !== 'string') {
    throw new Error('Aleph returned an invalid account response.');
  }
  const rawEmail = record.email;
  if (rawEmail !== undefined && rawEmail !== null && typeof rawEmail !== 'string') {
    throw new Error('Aleph returned an invalid account response.');
  }
  const userId = typeof rawUserId === 'string' ? rawUserId.trim() : '';
  if (!userId) return null;
  const email = typeof rawEmail === 'string' && rawEmail.trim() ? rawEmail.trim() : null;
  return { userId, email };
}

/** Ask the native backend whether a valid Aleph user is signed in. */
export async function alephAuthStatus(): Promise<AlephAuthUser | null> {
  const raw = await nativeInvoke<unknown>('aleph_auth_status', {});
  return parseAlephAuthUser(raw);
}

/**
 * Sign in with email/password. The password is passed straight to the native
 * command and is never retained, logged or forwarded to a remote transport.
 */
export async function alephAuthSignIn(
  email: string,
  password: string,
): Promise<AlephAuthUser | null> {
  const raw = await nativeInvoke<unknown>('aleph_auth_sign_in', {
    email: email.trim(),
    password,
  });
  return parseAlephAuthUser(raw);
}

/** Clear the native Aleph session. Callers clear local UI regardless. */
export async function alephAuthSignOut(): Promise<void> {
  await nativeInvoke<unknown>('aleph_auth_sign_out', {});
}
