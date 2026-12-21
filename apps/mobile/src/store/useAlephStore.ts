import { create } from 'zustand';
import {
  AlephApiError,
  approveLinkApi,
  connectDeviceApi,
  denyLinkApi,
  listDevices,
  lookupLinkApi,
  type AlephConnectResponse,
  type AlephDevice,
  type AlephPendingLink,
} from '../lib/alephApi';
import {
  clearStoredSession,
  ensureFreshAlephSession,
  refreshAlephSession,
  restoreAlephSession,
  signInWithPassword,
  signOutAleph,
  signUpWithPassword,
  type AlephSession,
  type AlephUser,
} from '../lib/alephAuth';
import { useAppStore } from './useAppStore';

export interface AlephConsoleTarget {
  accessUrl: string;
  deviceId: string;
  deviceName: string;
  tunnelId?: string;
  sessionId?: string;
  expiresAt?: string | null;
}

type ActionResult = { ok: true } | { ok: false; error: string };
type SignUpResult =
  | { ok: true; notice?: string }
  | { ok: false; error: string };
type LookupResult =
  | { ok: true; link: AlephPendingLink }
  | { ok: false; error: string };
type ApproveResult =
  | { ok: true; device?: AlephDevice }
  | { ok: false; error: string };

interface AlephState {
  hydrated: boolean;
  session: AlephSession | null;
  user: AlephUser | null;
  authBusy: boolean;
  authError: string | null;

  devices: AlephDevice[];
  devicesLoaded: boolean;
  devicesLoading: boolean;
  devicesError: string | null;
  relayOk: boolean | null;
  relayError: string | null;

  connectingDeviceId: string | null;
  connectError: string | null;
  consoleTarget: AlephConsoleTarget | null;
  pendingLinkCode: string | null;

  init: () => Promise<void>;
  signIn: (email: string, password: string) => Promise<ActionResult>;
  signUp: (email: string, password: string) => Promise<SignUpResult>;
  signOut: () => Promise<void>;
  clearAuthError: () => void;
  refreshDevices: (opts?: { silent?: boolean }) => Promise<void>;
  connectDevice: (device: AlephDevice) => Promise<ActionResult>;
  clearConnectError: () => void;
  clearConsole: () => void;
  setPendingLinkCode: (code: string | null) => void;
  lookupLink: (code: string) => Promise<LookupResult>;
  approveLink: (code: string) => Promise<ApproveResult>;
  denyLink: (code: string) => Promise<ActionResult>;
}

export function isDeviceConnectable(device: AlephDevice): boolean {
  const state = (device.state || '').toLowerCase();
  const revoked = Boolean(device.revoked_at) || state === 'revoked';
  return Boolean(device.online) && !revoked;
}

export function describeConnectError(err: unknown): string {
  if (err instanceof AlephApiError) {
    switch (err.code) {
      case 'DEVICE_OFFLINE':
        return 'This device is offline. Open Aleph Desktop to bring it online.';
      case 'SERVICE_NOT_REGISTERED':
        return 'This device has not registered the aleph-remote service yet.';
      case 'DEVICE_REVOKED':
        return 'This device has been revoked. Link it again from Aleph Desktop.';
      case 'SERVICE_ACK_TIMEOUT':
        return 'The device did not respond in time. Try connecting again.';
      case 'TUNNEL_CREATE_FAILED':
      case 'TUNNEL_FAILED':
        return err.message || 'Could not open a tunnel to this device.';
      default:
        return err.message || 'Could not connect to this device.';
    }
  }
  return err instanceof Error ? err.message : 'Could not connect to this device.';
}

function errorMessage(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback;
}

let devicesInFlight: Promise<void> | null = null;

export const useAlephStore = create<AlephState>((set, get) => {
  const invalidateSession = async () => {
    await clearStoredSession();
    set({
      session: null,
      user: null,
      devices: [],
      devicesLoaded: false,
      devicesLoading: false,
      devicesError: null,
      relayOk: null,
      relayError: null,
      connectingDeviceId: null,
      connectError: null,
      consoleTarget: null,
    });
    useAppStore.getState().disconnect();
  };

  const withFreshToken = async <T>(fn: (accessToken: string) => Promise<T>): Promise<T> => {
    const current = get().session;
    if (!current) {
      throw new AlephApiError(401, 'Sign in to your Aleph account.');
    }

    let session: AlephSession;
    try {
      session = await ensureFreshAlephSession(current);
    } catch {
      await invalidateSession();
      throw new AlephApiError(401, 'Your Aleph session expired. Sign in again.');
    }
    if (session !== current) {
      if (get().session?.user.id !== current.user.id) {
        throw new AlephApiError(401, 'Sign in to your Aleph account.');
      }
      set({ session, user: session.user });
    }

    try {
      return await fn(session.access_token);
    } catch (err) {
      if (err instanceof AlephApiError && err.status === 401) {
        try {
          const refreshed = await refreshAlephSession(session.refresh_token);
          if (get().session?.user.id !== session.user.id) {
            throw new AlephApiError(401, 'Sign in to your Aleph account.');
          }
          set({ session: refreshed, user: refreshed.user });
          return await fn(refreshed.access_token);
        } catch (refreshErr) {
          if (refreshErr instanceof AlephApiError && refreshErr.status === 0) {
            throw refreshErr;
          }
          await invalidateSession();
          throw new AlephApiError(401, 'Your Aleph session expired. Sign in again.');
        }
      }
      throw err;
    }
  };

  return {
    hydrated: false,
    session: null,
    user: null,
    authBusy: false,
    authError: null,

    devices: [],
    devicesLoaded: false,
    devicesLoading: false,
    devicesError: null,
    relayOk: null,
    relayError: null,

    connectingDeviceId: null,
    connectError: null,
    consoleTarget: null,
    pendingLinkCode: null,

    init: async () => {
      if (get().hydrated) return;
      try {
        const session = await restoreAlephSession();
        set({
          hydrated: true,
          session,
          user: session?.user ?? null,
        });
      } catch {
        set({ hydrated: true, session: null, user: null });
      }
    },

    clearAuthError: () => set({ authError: null }),

    signIn: async (email, password) => {
      if (get().authBusy) return { ok: false, error: 'Sign-in already in progress.' };
      set({ authBusy: true, authError: null });
      try {
        const session = await signInWithPassword(email, password);
        set({
          session,
          user: session.user,
          authBusy: false,
          authError: null,
          devices: [],
          devicesLoaded: false,
          devicesError: null,
          relayOk: null,
          relayError: null,
          connectError: null,
          consoleTarget: null,
        });
        return { ok: true };
      } catch (err) {
        const message = errorMessage(err, 'Could not sign in to Aleph.');
        set({ authBusy: false, authError: message });
        return { ok: false, error: message };
      }
    },

    signUp: async (email, password) => {
      if (get().authBusy) return { ok: false, error: 'Sign-up already in progress.' };
      set({ authBusy: true, authError: null });
      try {
        const result = await signUpWithPassword(email, password);
        if (result.session) {
          set({
            session: result.session,
            user: result.session.user,
            authBusy: false,
            authError: null,
            devices: [],
            devicesLoaded: false,
            devicesError: null,
            relayOk: null,
            relayError: null,
            connectError: null,
            consoleTarget: null,
          });
          return { ok: true };
        }
        set({ authBusy: false, authError: null });
        return { ok: true, notice: result.message };
      } catch (err) {
        const message = errorMessage(err, 'Could not create your Aleph account.');
        set({ authBusy: false, authError: message });
        return { ok: false, error: message };
      }
    },

    signOut: async () => {
      const current = get().session;
      try {
        await signOutAleph(current);
      } finally {
        set({
          session: null,
          user: null,
          authBusy: false,
          authError: null,
          devices: [],
          devicesLoaded: false,
          devicesLoading: false,
          devicesError: null,
          relayOk: null,
          relayError: null,
          connectingDeviceId: null,
          connectError: null,
          consoleTarget: null,
          pendingLinkCode: null,
        });
        useAppStore.getState().disconnect();
      }
    },

    refreshDevices: async (opts) => {
      const activeSession = get().session;
      if (!activeSession) return;
      const silent = Boolean(opts?.silent);
      if (silent && devicesInFlight) {
        return devicesInFlight;
      }
      const userId = activeSession.user.id;
      if (!silent) set({ devicesLoading: true, devicesError: null });

      const run = (async () => {
        try {
          const res = await withFreshToken((token) => listDevices(token));
          if (get().session?.user.id !== userId) return;
          const devices = Array.isArray(res?.devices)
            ? res.devices.filter(
                (device): device is AlephDevice =>
                  Boolean(device && typeof device === 'object' && typeof device.id === 'string'),
              )
            : [];
          set({
            devices,
            devicesLoaded: true,
            devicesLoading: false,
            devicesError: null,
            relayOk: typeof res?.relayOk === 'boolean' ? res.relayOk : null,
            relayError: res?.relayError ?? null,
          });
        } catch (err) {
          if (get().session?.user.id !== userId) return;
          set({
            devicesLoading: false,
            devicesError: errorMessage(err, 'Could not load linked devices.'),
          });
        }
      })();

      devicesInFlight = run;
      try {
        await run;
      } finally {
        if (devicesInFlight === run) devicesInFlight = null;
      }
    },

    connectDevice: async (device) => {
      if (!isDeviceConnectable(device)) {
        const state = (device.state || '').toLowerCase();
        const message =
          state === 'revoked' || device.revoked_at
            ? 'This device has been revoked. Link it again from Aleph Desktop.'
            : state === 'reconnecting'
              ? 'This device is reconnecting. Try again in a moment.'
              : 'This device is offline. Open Aleph Desktop to bring it online.';
        set({ connectError: message });
        return { ok: false, error: message };
      }
      if (get().connectingDeviceId) {
        return { ok: false, error: 'A connection is already in progress.' };
      }
      set({ connectingDeviceId: device.id, connectError: null });
      try {
        const res: AlephConnectResponse = await withFreshToken((token) =>
          connectDeviceApi(token, device.id),
        );
        if (!res?.access_url) {
          throw new AlephApiError(502, 'Aleph did not return a remote console URL.');
        }
        set({
          connectingDeviceId: null,
          connectError: null,
          consoleTarget: {
            accessUrl: res.access_url,
            deviceId: device.id,
            deviceName: device.name,
            tunnelId: res.tunnel_id,
            sessionId: res.session_id,
            expiresAt: res.expires_at ?? null,
          },
        });
        return { ok: true };
      } catch (err) {
        const message = describeConnectError(err);
        if (get().session) set({ connectingDeviceId: null, connectError: message });
        return { ok: false, error: message };
      }
    },

    clearConnectError: () => set({ connectError: null }),

    clearConsole: () => set({ consoleTarget: null }),

    setPendingLinkCode: (code) => set({ pendingLinkCode: code }),

    lookupLink: async (code) => {
      try {
        const link = await withFreshToken((token) => lookupLinkApi(token, code));
        return { ok: true, link };
      } catch (err) {
        return { ok: false, error: errorMessage(err, 'Could not look up that linking code.') };
      }
    },

    approveLink: async (code) => {
      try {
        const res = await withFreshToken((token) => approveLinkApi(token, code));
        await get().refreshDevices({ silent: true });
        return { ok: true, device: res?.device };
      } catch (err) {
        return { ok: false, error: errorMessage(err, 'Could not link this device.') };
      }
    },

    denyLink: async (code) => {
      try {
        await withFreshToken((token) => denyLinkApi(token, code));
        return { ok: true };
      } catch (err) {
        return { ok: false, error: errorMessage(err, 'Could not deny this link request.') };
      }
    },
  };
});
