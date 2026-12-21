import AsyncStorage from '@react-native-async-storage/async-storage';
import * as SecureStore from 'expo-secure-store';
import { Platform } from 'react-native';
import { SUPABASE_PUBLISHABLE_KEY, SUPABASE_URL } from './alephConfig';

const SESSION_KEY = 'aleph.auth.session.v1';
const REFRESH_MARGIN_MS = 60_000;
const REQUEST_TIMEOUT_MS = 15_000;

export interface AlephUser {
  id: string;
  email?: string | null;
}

export interface AlephSession {
  access_token: string;
  refresh_token: string;
  token_type?: string;
  expires_at: number; // epoch milliseconds
  user: AlephUser;
}

interface RawAuthResponse {
  access_token?: string;
  refresh_token?: string;
  token_type?: string;
  expires_in?: number;
  expires_at?: number;
  user?: RawUser;
}

interface RawUser {
  id?: string;
  email?: string | null;
  [key: string]: unknown;
}

export class AlephAuthError extends Error {
  readonly status: number;
  readonly code?: string;

  constructor(status: number, message: string, code?: string) {
    super(message);
    this.name = 'AlephAuthError';
    this.status = status;
    this.code = code;
  }
}

const memoryFallback = new Map<string, string>();

async function storageGet(key: string): Promise<string | null> {
  if (Platform.OS === 'web') {
    try {
      return await AsyncStorage.getItem(key);
    } catch {
      return memoryFallback.get(key) ?? null;
    }
  }
  try {
    const value = await SecureStore.getItemAsync(key);
    if (value) return value;
  } catch {
    // fall through to AsyncStorage
  }
  try {
    const value = await AsyncStorage.getItem(key);
    if (value) return value;
  } catch {
    // fall through to memory
  }
  return memoryFallback.get(key) ?? null;
}

async function storageSet(key: string, value: string): Promise<void> {
  memoryFallback.set(key, value);
  if (Platform.OS !== 'web') {
    try {
      await SecureStore.setItemAsync(key, value);
      return;
    } catch {
      // fall through to AsyncStorage
    }
  }
  try {
    await AsyncStorage.setItem(key, value);
  } catch {
    // keep in memory if storage is unavailable
  }
}

async function storageDelete(key: string): Promise<void> {
  memoryFallback.delete(key);
  if (Platform.OS !== 'web') {
    try {
      await SecureStore.deleteItemAsync(key);
    } catch {
      // ignore
    }
  }
  try {
    await AsyncStorage.removeItem(key);
  } catch {
    // ignore
  }
}

function toUser(raw: RawUser | undefined | null): AlephUser {
  return {
    id: typeof raw?.id === 'string' ? raw.id : '',
    email: typeof raw?.email === 'string' ? raw.email : null,
  };
}

function toSession(raw: RawAuthResponse): AlephSession {
  if (!raw.access_token || !raw.refresh_token) {
    throw new AlephAuthError(500, 'Aleph sign-in did not return a session.');
  }
  const expiresAt =
    typeof raw.expires_at === 'number' && Number.isFinite(raw.expires_at)
      ? raw.expires_at * 1000
      : Date.now() + (typeof raw.expires_in === 'number' ? raw.expires_in : 3600) * 1000;
  return {
    access_token: raw.access_token,
    refresh_token: raw.refresh_token,
    token_type: raw.token_type || 'bearer',
    expires_at: expiresAt,
    user: toUser(raw.user),
  };
}

function friendlyMessage(status: number, rawMessage: string, code?: string): string {
  const lower = rawMessage.toLowerCase();
  const codeLower = (code || '').toLowerCase();
  if (
    codeLower === 'invalid_credentials' ||
    lower.includes('invalid login credentials') ||
    lower.includes('invalid credentials')
  ) {
    return 'Incorrect email or password.';
  }
  if (codeLower === 'email_not_confirmed' || lower.includes('email not confirmed')) {
    return 'Your email has not been confirmed yet. Check your inbox, then sign in.';
  }
  if (
    codeLower === 'user_already_exists' ||
    lower.includes('already registered') ||
    lower.includes('already exists')
  ) {
    return 'An account with this email already exists. Sign in instead.';
  }
  if (codeLower === 'over_request_rate_limit' || status === 429) {
    return 'Too many attempts. Wait a moment and try again.';
  }
  if (codeLower === 'weak_password' || lower.includes('password should be')) {
    return rawMessage || 'Choose a stronger password (at least 6 characters).';
  }
  if (lower.includes('network request failed') || lower.includes('failed to fetch')) {
    return 'Could not reach Aleph. Check your connection and try again.';
  }
  return rawMessage || `Aleph request failed (${status}).`;
}

async function parseError(res: Response): Promise<AlephAuthError> {
  let payload: Record<string, unknown> | null = null;
  const text = await res.text().catch(() => '');
  if (text) {
    try {
      const parsed = JSON.parse(text);
      if (parsed && typeof parsed === 'object') payload = parsed as Record<string, unknown>;
    } catch {
      payload = null;
    }
  }
  const code =
    (typeof payload?.error_code === 'string' && payload.error_code) ||
    (typeof payload?.code === 'string' && payload.code) ||
    (typeof payload?.code === 'number' ? String(payload.code) : undefined);
  const rawMessage =
    (typeof payload?.msg === 'string' && payload.msg) ||
    (typeof payload?.error_description === 'string' && payload.error_description) ||
    (typeof payload?.message === 'string' && payload.message) ||
    (typeof payload?.error === 'string' && payload.error) ||
    text ||
    `HTTP ${res.status}`;
  return new AlephAuthError(res.status, friendlyMessage(res.status, rawMessage, code), code);
}

async function authFetch(path: string, init: RequestInit = {}): Promise<Response> {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS);
  try {
    return await fetch(`${SUPABASE_URL}${path}`, {
      ...init,
      signal: controller.signal,
      headers: {
        apikey: SUPABASE_PUBLISHABLE_KEY,
        ...(init.body ? { 'Content-Type': 'application/json' } : {}),
        ...(init.headers || {}),
      },
    });
  } catch (err) {
    if ((err as Error)?.name === 'AbortError') {
      throw new AlephAuthError(0, 'Aleph request timed out. Check your connection and try again.');
    }
    throw new AlephAuthError(
      0,
      friendlyMessage(0, err instanceof Error ? err.message : 'Network request failed'),
    );
  } finally {
    clearTimeout(timeout);
  }
}

export async function loadStoredSession(): Promise<AlephSession | null> {
  const raw = await storageGet(SESSION_KEY);
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<AlephSession>;
    if (
      typeof parsed.access_token !== 'string' ||
      !parsed.access_token ||
      typeof parsed.refresh_token !== 'string' ||
      !parsed.refresh_token
    ) {
      return null;
    }
    return {
      access_token: parsed.access_token,
      refresh_token: parsed.refresh_token,
      token_type: typeof parsed.token_type === 'string' ? parsed.token_type : 'bearer',
      expires_at:
        typeof parsed.expires_at === 'number' && Number.isFinite(parsed.expires_at)
          ? parsed.expires_at
          : 0,
      user: toUser(parsed.user as RawUser | undefined),
    };
  } catch {
    return null;
  }
}

export async function saveSession(session: AlephSession): Promise<void> {
  // Keep only what the app needs so the value stays compact for SecureStore.
  const compact: AlephSession = {
    access_token: session.access_token,
    refresh_token: session.refresh_token,
    token_type: session.token_type || 'bearer',
    expires_at: session.expires_at,
    user: { id: session.user.id, email: session.user.email ?? null },
  };
  await storageSet(SESSION_KEY, JSON.stringify(compact));
}

export async function clearStoredSession(): Promise<void> {
  await storageDelete(SESSION_KEY);
}

export async function signInWithPassword(email: string, password: string): Promise<AlephSession> {
  const res = await authFetch('/auth/v1/token?grant_type=password', {
    method: 'POST',
    body: JSON.stringify({ email: email.trim(), password }),
  });
  if (!res.ok) throw await parseError(res);
  const payload = (await res.json()) as RawAuthResponse;
  const session = toSession(payload);
  await saveSession(session);
  return session;
}

export async function signUpWithPassword(
  email: string,
  password: string,
): Promise<{ session: AlephSession | null; needsConfirmation: boolean; message?: string }> {
  const res = await authFetch('/auth/v1/signup', {
    method: 'POST',
    body: JSON.stringify({ email: email.trim(), password }),
  });
  if (!res.ok) throw await parseError(res);
  const payload = (await res.json()) as RawAuthResponse & {
    session?: RawAuthResponse | null;
    user?: RawUser;
  };
  const rawSession = payload.access_token ? payload : payload.session;
  if (rawSession?.access_token && rawSession.refresh_token) {
    const session = toSession({ ...rawSession, user: rawSession.user ?? payload.user });
    await saveSession(session);
    return { session, needsConfirmation: false };
  }
  return {
    session: null,
    needsConfirmation: true,
    message:
      'Account created. Check your email to confirm it, then sign in with your password.',
  };
}

export async function refreshAlephSession(refreshToken: string): Promise<AlephSession> {
  if (!refreshToken) {
    throw new AlephAuthError(401, 'Your Aleph session has expired. Sign in again.');
  }
  const res = await authFetch('/auth/v1/token?grant_type=refresh_token', {
    method: 'POST',
    body: JSON.stringify({ refresh_token: refreshToken }),
  });
  if (!res.ok) throw await parseError(res);
  const payload = (await res.json()) as RawAuthResponse;
  const session = toSession(payload);
  await saveSession(session);
  return session;
}

export async function getAlephUser(accessToken: string): Promise<AlephUser> {
  const res = await authFetch('/auth/v1/user', {
    method: 'GET',
    headers: { Authorization: `Bearer ${accessToken}` },
  });
  if (!res.ok) throw await parseError(res);
  const payload = (await res.json()) as RawUser;
  return toUser(payload);
}

export async function restoreAlephSession(): Promise<AlephSession | null> {
  const stored = await loadStoredSession();
  if (!stored) return null;
  if (stored.expires_at <= Date.now() + REFRESH_MARGIN_MS) {
    try {
      return await refreshAlephSession(stored.refresh_token);
    } catch {
      await clearStoredSession();
      return null;
    }
  }
  return stored;
}

export async function ensureFreshAlephSession(session: AlephSession): Promise<AlephSession> {
  if (session.expires_at > Date.now() + REFRESH_MARGIN_MS) return session;
  return refreshAlephSession(session.refresh_token);
}

export async function signOutAleph(session: AlephSession | null): Promise<void> {
  try {
    if (session?.access_token) {
      const controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), 4000);
      try {
        await fetch(`${SUPABASE_URL}/auth/v1/logout`, {
          method: 'POST',
          signal: controller.signal,
          headers: {
            apikey: SUPABASE_PUBLISHABLE_KEY,
            Authorization: `Bearer ${session.access_token}`,
          },
        });
      } catch {
        // best effort; local sign-out still completes
      } finally {
        clearTimeout(timeout);
      }
    }
  } finally {
    await clearStoredSession();
  }
}
