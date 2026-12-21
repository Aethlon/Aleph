import { describe, expect, it, vi } from 'vitest';
import {
  WORKSPACE_LEGACY_KEY,
  WORKSPACE_SNAPSHOT_KEY,
  WORKSPACE_SNAPSHOT_MARKER,
  WORKSPACE_SNAPSHOT_VERSION,
  captureWorkspaceSnapshot,
  readWorkspaceSnapshot,
  writeWorkspaceSnapshot,
} from '../persistence/workspaceRestore';
import type { LayoutStorageLike } from '../persistence/layoutStorage';
import { IDE_LAYOUT } from '../layouts/ide.layout';

function memoryStorage(seed: Record<string, string> = {}): LayoutStorageLike & {
  dump: () => Record<string, string>;
} {
  const map = new Map(Object.entries(seed));
  return {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => {
      map.set(key, value);
    },
    dump: () => Object.fromEntries(map),
  };
}

describe('workspace restore', () => {
  it('migrates the legacy unversioned blob and rewrites it in the current shape', () => {
    const storage = memoryStorage({
      [WORKSPACE_LEGACY_KEY]: JSON.stringify({
        panel: 'git',
        last: 'files',
        layout: { 'tool-panel': 20, center: 60, 'chat-panel': 20 },
      }),
    });
    const diagnostic = vi.fn();
    const result = readWorkspaceSnapshot({ storage, preset: IDE_LAYOUT, onDiagnostic: diagnostic });

    expect(result.source).toBe('legacy');
    expect(result.migrated).toBe(true);
    expect(result.snapshot.activePanel).toBe('git');
    expect(result.snapshot.lastPanel).toBe('files');
    expect(result.snapshot.layouts['haru-main-layout']).toEqual({
      'tool-panel': 20,
      center: 60,
      'chat-panel': 20,
    });
    expect(diagnostic).not.toHaveBeenCalled();

    const persisted = JSON.parse(storage.dump()[WORKSPACE_SNAPSHOT_KEY]) as Record<string, unknown>;
    expect(persisted[WORKSPACE_SNAPSHOT_MARKER]).toBe(true);
    expect(persisted.version).toBe(WORKSPACE_SNAPSHOT_VERSION);

    // The second read is the current version, not a migration.
    const again = readWorkspaceSnapshot({ storage, preset: IDE_LAYOUT, onDiagnostic: diagnostic });
    expect(again.source).toBe('current');
    expect(again.migrated).toBe(false);
  });

  it('prunes regions and panel ids the preset no longer declares', () => {
    const storage = memoryStorage({
      [WORKSPACE_SNAPSHOT_KEY]: JSON.stringify({
        [WORKSPACE_SNAPSHOT_MARKER]: true,
        version: WORKSPACE_SNAPSHOT_VERSION,
        activePanel: 'git',
        lastPanel: 'files',
        layouts: {
          'haru-main-layout': { 'tool-panel': 20, center: 60, 'chat-panel': 20, retired: 10 },
          'gone-region': { panel: 100 },
        },
        dock: { activeTab: 'missing', tabs: ['review', 'runs'] },
        savedAt: 1,
      }),
    });
    const diagnostic = vi.fn();
    const result = readWorkspaceSnapshot({ storage, preset: IDE_LAYOUT, onDiagnostic: diagnostic });

    expect(result.migrated).toBe(true);
    expect(result.snapshot.layouts['haru-main-layout']).toEqual({
      'tool-panel': 20,
      center: 60,
      'chat-panel': 20,
    });
    expect(result.snapshot.layouts['gone-region']).toBeUndefined();
    // A stale active dock tab falls back to the first real one.
    expect(result.snapshot.dock.activeTab).toBe('review');
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'unknown-panels' }));
  });

  it('never overwrites a snapshot written by a newer version', () => {
    const future = JSON.stringify({
      [WORKSPACE_SNAPSHOT_MARKER]: true,
      version: WORKSPACE_SNAPSHOT_VERSION + 5,
      activePanel: 'memory',
      lastPanel: 'memory',
      layouts: {},
      dock: { activeTab: null, tabs: [] },
      savedAt: 1,
    });
    const storage = memoryStorage({ [WORKSPACE_SNAPSHOT_KEY]: future });
    const diagnostic = vi.fn();
    const result = readWorkspaceSnapshot({ storage, preset: IDE_LAYOUT, onDiagnostic: diagnostic });

    expect(result.source).toBe('default');
    expect(result.snapshot.activePanel).toBeNull();
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'unknown-version' }));
    expect(storage.dump()[WORKSPACE_SNAPSHOT_KEY]).toBe(future);
  });

  it('refuses to write over a snapshot from a newer version', () => {
    const future = JSON.stringify({
      [WORKSPACE_SNAPSHOT_MARKER]: true,
      version: WORKSPACE_SNAPSHOT_VERSION + 5,
      activePanel: 'memory',
      lastPanel: 'memory',
      layouts: {},
      dock: { activeTab: null, tabs: [] },
      savedAt: 1,
    });
    const storage = memoryStorage({ [WORKSPACE_SNAPSHOT_KEY]: future });
    const diagnostic = vi.fn();
    const wrote = writeWorkspaceSnapshot(
      captureWorkspaceSnapshot({ activePanel: 'files', lastPanel: 'files' }),
      storage,
      diagnostic,
    );

    expect(wrote).toBe(false);
    expect(storage.dump()[WORKSPACE_SNAPSHOT_KEY]).toBe(future);
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'unknown-version' }));
  });

  it('captures and writes a versioned snapshot', () => {
    const storage = memoryStorage();
    const snapshot = captureWorkspaceSnapshot({
      activePanel: 'files',
      lastPanel: 'git',
      layouts: { 'haru-main-layout': { 'tool-panel': 25, center: 50, 'chat-panel': 25 } },
      dock: { activeTab: 'review', tabs: ['review'] },
      now: 42,
    });
    expect(snapshot.version).toBe(WORKSPACE_SNAPSHOT_VERSION);
    expect(writeWorkspaceSnapshot(snapshot, storage, vi.fn())).toBe(true);
    const persisted = JSON.parse(storage.dump()[WORKSPACE_SNAPSHOT_KEY]) as Record<string, unknown>;
    expect(persisted.savedAt).toBe(42);
    expect(persisted.layouts).toEqual(snapshot.layouts);
  });

  it('falls back to defaults on invalid JSON without throwing', () => {
    const storage = memoryStorage({ [WORKSPACE_SNAPSHOT_KEY]: '{not json' });
    const result = readWorkspaceSnapshot({ storage, preset: IDE_LAYOUT, onDiagnostic: vi.fn() });
    expect(result.source).toBe('default');
    expect(result.snapshot).toMatchObject({ version: WORKSPACE_SNAPSHOT_VERSION, activePanel: null });
  });
});
