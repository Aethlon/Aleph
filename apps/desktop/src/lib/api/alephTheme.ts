/**
 * Native Aleph theme preference bridge for the desktop renderer.
 *
 * The theme commands are intentionally invoked through Tauri's native
 * `__TAURI_INTERNALS__.invoke`, NOT through `lib/transport`: the transport can
 * be pointed at a remote control plane, while these commands must stay on the
 * native path where the Rust bridge owns the session token and the trusted
 * dashboard origin. The token never enters the webview.
 */

/** Dashboard theme preference as returned by `aleph_theme_get`. */
export interface AlephThemePreference {
  theme: string | null;
  updatedAt: string | null;
}

/** Dashboard theme preference as returned by `aleph_theme_set`. */
export interface AlephThemeUpdate {
  theme: string;
  updatedAt: string;
}

type RawRecord = Record<string, unknown>;

interface TauriInternals {
  invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
}

function nativeInvoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (typeof window === 'undefined') {
    return Promise.reject(new Error('The native Aleph theme bridge is unavailable in this window.'));
  }
  const internals = (window as unknown as { __TAURI_INTERNALS__?: TauriInternals })
    .__TAURI_INTERNALS__;
  if (!internals || typeof internals.invoke !== 'function') {
    return Promise.reject(new Error('The native Aleph theme bridge is unavailable in this window.'));
  }
  try {
    return Promise.resolve(internals.invoke(cmd, args) as Promise<T>);
  } catch (error) {
    return Promise.reject(error);
  }
}

function asRecord(value: unknown): RawRecord {
  return value && typeof value === 'object' && !Array.isArray(value) ? (value as RawRecord) : {};
}

function pickNullableString(obj: RawRecord, keys: string[]): string | null {
  for (const key of keys) {
    const value = obj[key];
    if (typeof value === 'string') return value;
    if (value === null) return null;
  }
  return null;
}

export function normalizeAlephThemePreference(raw: unknown): AlephThemePreference {
  const obj = asRecord(raw);
  const theme = pickNullableString(obj, ['theme']);
  const updatedAt = pickNullableString(obj, ['updatedAt', 'updated_at']);
  return {
    theme: theme && theme.trim() ? theme.trim() : null,
    updatedAt: updatedAt && updatedAt.trim() ? updatedAt : null,
  };
}

export function normalizeAlephThemeUpdate(raw: unknown): AlephThemeUpdate {
  const obj = asRecord(raw);
  const theme = pickNullableString(obj, ['theme']);
  if (!theme || !theme.trim()) {
    throw new Error('Aleph dashboard did not return the saved theme.');
  }
  const updatedAt = pickNullableString(obj, ['updatedAt', 'updated_at']);
  return {
    theme: theme.trim(),
    updatedAt: updatedAt ?? '',
  };
}

/**
 * Read the signed-in user's dashboard theme preference through the native
 * authenticated bridge. The access token never crosses into the webview.
 */
export async function alephThemeGet(): Promise<AlephThemePreference> {
  const raw = await nativeInvoke<unknown>('aleph_theme_get');
  return normalizeAlephThemePreference(raw);
}

/**
 * Save the signed-in user's dashboard theme preference through the native
 * authenticated bridge.
 */
export async function alephThemeSet(theme: string): Promise<AlephThemeUpdate> {
  const raw = await nativeInvoke<unknown>('aleph_theme_set', { theme });
  return normalizeAlephThemeUpdate(raw);
}

/**
 * Current authenticated Aleph user id. Used to scope the offline theme queue so
 * one account's pending change can never be flushed into another account.
 */
export async function alephAuthUserId(): Promise<string | null> {
  const raw = await nativeInvoke<unknown>('aleph_auth_status');
  const obj = asRecord(raw);
  const id = pickNullableString(obj, ['userId', 'user_id']);
  return id && id.trim() ? id.trim() : null;
}
