import { invoke } from '../transport';
import type { AppConfig } from '../../store/types';

export async function getConfig(): Promise<AppConfig> {
  return invoke<AppConfig>('get_config');
}

export async function setConfig(key: string, value: unknown): Promise<void> {
  return invoke('set_config', { key, value });
}

export async function getFeatureFlags(): Promise<{ ai: boolean; agent: boolean; indexer: boolean; chat: boolean }> {
  return invoke('get_feature_flags');
}

export async function saveStateSnapshot(snapshot: string): Promise<void> {
  return invoke('save_state_snapshot', { snapshot });
}

export async function getStateSnapshot(): Promise<string | null> {
  return invoke('get_state_snapshot');
}
