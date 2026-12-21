import AsyncStorage from '@react-native-async-storage/async-storage';
import * as SecureStore from 'expo-secure-store';
import { Platform } from 'react-native';
import type { ThemeMode } from '../theme/tokens';
import type { HostProfile } from './types';

const KEYS = {
  hosts: 'haru.mobile.hosts.v1',
  activeHostId: 'haru.mobile.activeHostId.v1',
  themeMode: 'haru.mobile.themeMode.v1',
  pinnedThreads: 'haru.mobile.pinnedThreads.v1',
  pinnedProjects: 'haru.mobile.pinnedProjects.v1',
  drafts: 'haru.mobile.drafts.v1',
  selectedProvider: 'haru.mobile.provider.v1',
  selectedModel: 'haru.mobile.model.v1',
  thinkingLevel: 'haru.mobile.thinking.v1',
  tokenPrefix: 'haru.mobile.token.',
};

const memFallback = new Map<string, string>();

async function safeGetItem(key: string): Promise<string | null> {
  try {
    return await AsyncStorage.getItem(key);
  } catch {
    return memFallback.get(key) ?? null;
  }
}

async function safeSetItem(key: string, value: string): Promise<void> {
  memFallback.set(key, value);
  try {
    await AsyncStorage.setItem(key, value);
  } catch {
    // keep in memory if storage is unavailable
  }
}

export async function saveHostToken(hostId: string, token: string): Promise<void> {
  const key = `${KEYS.tokenPrefix}${hostId}`;
  memFallback.set(key, token);
  if (Platform.OS === 'web') {
    await safeSetItem(key, token);
    return;
  }
  try {
    await SecureStore.setItemAsync(key, token);
  } catch {
    await safeSetItem(key, token);
  }
}

export async function loadHostToken(hostId: string): Promise<string | null> {
  const key = `${KEYS.tokenPrefix}${hostId}`;
  if (Platform.OS === 'web') {
    return safeGetItem(key);
  }
  try {
    const val = await SecureStore.getItemAsync(key);
    if (val) return val;
  } catch {
    // fallback below
  }
  return safeGetItem(key);
}

export async function deleteHostToken(hostId: string): Promise<void> {
  const key = `${KEYS.tokenPrefix}${hostId}`;
  memFallback.delete(key);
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

export async function loadHosts(): Promise<{ hosts: HostProfile[]; activeHostId: string | null }> {
  const [rawHosts, activeHostId] = await Promise.all([
    safeGetItem(KEYS.hosts),
    safeGetItem(KEYS.activeHostId),
  ]);
  let hosts: HostProfile[] = [];
  if (rawHosts) {
    try {
      const parsed = JSON.parse(rawHosts);
      if (Array.isArray(parsed)) hosts = parsed;
    } catch {
      hosts = [];
    }
  }
  return { hosts, activeHostId };
}

export async function saveHosts(hosts: HostProfile[], activeHostId: string | null): Promise<void> {
  await Promise.all([
    safeSetItem(KEYS.hosts, JSON.stringify(hosts)),
    safeSetItem(KEYS.activeHostId, activeHostId ?? ''),
  ]);
}

export async function loadPreferences(): Promise<{
  themeMode: ThemeMode;
  pinnedThreads: string[];
  pinnedProjects: string[];
  drafts: Record<string, string>;
  provider: string | null;
  model: string | null;
  thinkingLevel: string | null;
}> {
  const [themeRaw, ptRaw, ppRaw, draftsRaw, provider, model, thinkingLevel] = await Promise.all([
    safeGetItem(KEYS.themeMode),
    safeGetItem(KEYS.pinnedThreads),
    safeGetItem(KEYS.pinnedProjects),
    safeGetItem(KEYS.drafts),
    safeGetItem(KEYS.selectedProvider),
    safeGetItem(KEYS.selectedModel),
    safeGetItem(KEYS.thinkingLevel),
  ]);

  const parseArray = (raw: string | null): string[] => {
    if (!raw) return [];
    try {
      const v = JSON.parse(raw);
      return Array.isArray(v) ? v.filter((x) => typeof x === 'string') : [];
    } catch {
      return [];
    }
  };
  const parseRecord = (raw: string | null): Record<string, string> => {
    if (!raw) return {};
    try {
      const v = JSON.parse(raw);
      return v && typeof v === 'object' ? v : {};
    } catch {
      return {};
    }
  };

  const themeMode: ThemeMode =
    themeRaw === 'light' || themeRaw === 'system' || themeRaw === 'dark' ? themeRaw : 'dark';

  return {
    themeMode,
    pinnedThreads: parseArray(ptRaw),
    pinnedProjects: parseArray(ppRaw),
    drafts: parseRecord(draftsRaw),
    provider: provider || null,
    model: model || null,
    thinkingLevel: thinkingLevel || null,
  };
}

export async function saveThemeMode(mode: ThemeMode): Promise<void> {
  await safeSetItem(KEYS.themeMode, mode);
}

export async function savePinnedThreads(ids: string[]): Promise<void> {
  await safeSetItem(KEYS.pinnedThreads, JSON.stringify(ids));
}

export async function savePinnedProjects(paths: string[]): Promise<void> {
  await safeSetItem(KEYS.pinnedProjects, JSON.stringify(paths));
}

export async function saveDrafts(drafts: Record<string, string>): Promise<void> {
  await safeSetItem(KEYS.drafts, JSON.stringify(drafts));
}

export async function saveModelPref(
  provider: string | null,
  model: string | null,
  thinkingLevel: string | null,
): Promise<void> {
  await Promise.all([
    safeSetItem(KEYS.selectedProvider, provider ?? ''),
    safeSetItem(KEYS.selectedModel, model ?? ''),
    safeSetItem(KEYS.thinkingLevel, thinkingLevel ?? ''),
  ]);
}
