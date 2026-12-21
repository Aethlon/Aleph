import { create } from 'zustand';
import { persist } from 'zustand/middleware';

/**
 * Storage-tab preferences. A separate key (`haru-storage-settings`) from the
 * main UI blob so the retention choice survives a settings reset and the
 * embedded agent window reads the same value as the IDE page.
 */
export const STORAGE_RETENTION_MIN = 1;
export const STORAGE_RETENTION_MAX = 3650;
export const STORAGE_RETENTION_DEFAULT = 30;

interface StorageSettings {
  /** Logs and old session rows older than this many days are eligible. */
  retentionDays: number;
  setRetentionDays: (days: number) => void;
}

function clampDays(value: number): number {
  if (!Number.isFinite(value)) return STORAGE_RETENTION_DEFAULT;
  return Math.min(
    STORAGE_RETENTION_MAX,
    Math.max(STORAGE_RETENTION_MIN, Math.round(value)),
  );
}

export const useStorageSettings = create<StorageSettings>()(
  persist(
    (set) => ({
      retentionDays: STORAGE_RETENTION_DEFAULT,
      setRetentionDays: (days) => set({ retentionDays: clampDays(days) }),
    }),
    {
      name: 'haru-storage-settings',
      version: 1,
      merge: (persisted, current) => {
        const saved = (persisted ?? {}) as Partial<StorageSettings>;
        return {
          ...current,
          retentionDays: clampDays(
            typeof saved.retentionDays === 'number'
              ? saved.retentionDays
              : STORAGE_RETENTION_DEFAULT,
          ),
        };
      },
    },
  ),
);
