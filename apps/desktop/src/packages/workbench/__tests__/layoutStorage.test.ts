import { describe, expect, it, vi } from 'vitest';
import {
  ADE_LAYOUT_STORAGE_KEY,
  ADE_LEGACY_PREFS_KEY,
  LAYOUT_ENVELOPE_MARKER,
  createLayoutStorage,
  readAdePanelLayout,
  writeAdePanelLayout,
  shouldPersistLayout,
  type LayoutStorageLike,
} from '../persistence/layoutStorage';
import { IDE_LAYOUT, IDE_MAIN_REGION_SPEC } from '../layouts/ide.layout';
import { ADE_WORKSPACE_PANEL_SIZE } from '../layouts/ade.layout';

const KEY = 'react-resizable-panels:haru-main-layout';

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

describe('versioned IDE layout storage', () => {
  it('migrates a legacy raw layout in place and returns it unchanged', () => {
    const legacy = JSON.stringify({ 'tool-panel': 22, center: 55, 'chat-panel': 23 });
    const base = memoryStorage({ [KEY]: legacy });
    const diagnostic = vi.fn();
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: diagnostic,
    });

    expect(storage.getItem(KEY)).toBe(legacy);

    const persisted = JSON.parse(base.getItem(KEY) ?? '{}') as Record<string, unknown>;
    expect(persisted[LAYOUT_ENVELOPE_MARKER]).toBe(true);
    expect(persisted.version).toBe(1);
    expect(persisted.region).toBe('haru-main-layout');
    expect(persisted.layout).toEqual({ 'tool-panel': 22, center: 55, 'chat-panel': 23 });
    expect(diagnostic).not.toHaveBeenCalled();
  });

  it('keeps a valid current layout exactly as stored', () => {
    const layout = { 'tool-panel': 18, center: 60, 'chat-panel': 22 };
    const envelope = JSON.stringify({
      [LAYOUT_ENVELOPE_MARKER]: true,
      version: 1,
      preset: 'haru-ide',
      region: 'haru-main-layout',
      savedAt: 123,
      layout,
    });
    const base = memoryStorage({ [KEY]: envelope });
    const diagnostic = vi.fn();
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: diagnostic,
    });

    expect(storage.getItem(KEY)).toBe(JSON.stringify(layout));
    expect(base.getItem(KEY)).toBe(envelope);
    expect(diagnostic).not.toHaveBeenCalled();
  });

  it('accepts the nested panelIds form the library writes', () => {
    const layout = { 'tool-panel,center,chat-panel': { layout: [20, 50, 30] } };
    const base = memoryStorage({ [KEY]: JSON.stringify(layout) });
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: vi.fn(),
    });

    expect(storage.getItem(KEY)).toBe(JSON.stringify(layout));
    expect(JSON.parse(base.getItem(KEY) ?? '{}').layout).toEqual(layout);
  });

  it('falls back on invalid JSON without throwing and reports it', () => {
    const base = memoryStorage({ [KEY]: '{not json' });
    const diagnostic = vi.fn();
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: diagnostic,
    });

    expect(() => storage.getItem(KEY)).not.toThrow();
    expect(storage.getItem(KEY)).toBeNull();
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'invalid-json' }));
  });

  it('rejects panel ids that are not part of the region', () => {
    const base = memoryStorage({ [KEY]: JSON.stringify({ 'retired-panel': 40, center: 60 }) });
    const diagnostic = vi.fn();
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: diagnostic,
    });

    expect(storage.getItem(KEY)).toBeNull();
    expect(diagnostic).toHaveBeenCalledWith(
      expect.objectContaining({ reason: 'unknown-panels', detail: 'retired-panel' }),
    );
  });

  it('never overwrites a layout written by a newer version', () => {
    const future = JSON.stringify({
      [LAYOUT_ENVELOPE_MARKER]: true,
      version: 99,
      preset: 'haru-ide',
      region: 'haru-main-layout',
      savedAt: 1,
      layout: { 'tool-panel': 20, center: 50, 'chat-panel': 30 },
    });
    const base = memoryStorage({ [KEY]: future });
    const diagnostic = vi.fn();
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: diagnostic,
    });

    expect(storage.getItem(KEY)).toBeNull();
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'unknown-version' }));
    expect(storage.lockedKeys()).toEqual([KEY]);

    storage.setItem(KEY, JSON.stringify({ 'tool-panel': 10, center: 80, 'chat-panel': 10 }));
    expect(base.getItem(KEY)).toBe(future);
  });

  it('writes a versioned envelope and rejects an invalid layout', () => {
    const base = memoryStorage();
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: vi.fn(),
    });

    storage.setItem(KEY, JSON.stringify({ 'tool-panel': 25, center: 50, 'chat-panel': 25 }));
    const written = JSON.parse(base.getItem(KEY) ?? '{}') as Record<string, unknown>;
    expect(written[LAYOUT_ENVELOPE_MARKER]).toBe(true);
    expect(written.layout).toEqual({ 'tool-panel': 25, center: 50, 'chat-panel': 25 });

    storage.setItem(KEY, JSON.stringify({ 'not-a-panel': 100 }));
    expect(JSON.parse(base.getItem(KEY) ?? '{}').layout).toEqual({
      'tool-panel': 25,
      center: 50,
      'chat-panel': 25,
    });
  });

  it('uses the same adapter for the centre region', () => {
    const centerKey = 'react-resizable-panels:haru-center-layout';
    const base = memoryStorage({
      [centerKey]: JSON.stringify({ 'editor-stage': 70, 'terminal-panel': 30 }),
    });
    const storage = createLayoutStorage({
      base,
      region: IDE_LAYOUT.regions[1],
      preset: IDE_LAYOUT.id,
      onDiagnostic: vi.fn(),
    });

    expect(storage.getItem(centerKey)).toBe(JSON.stringify({ 'editor-stage': 70, 'terminal-panel': 30 }));
    expect(JSON.parse(base.getItem(centerKey) ?? '{}').region).toBe('haru-center-layout');
  });
});

describe('ADE panel layout migration', () => {
  it('migrates the legacy reviewWidth out of the zustand prefs blob', () => {
    const base = memoryStorage({
      [ADE_LEGACY_PREFS_KEY]: JSON.stringify({ state: { reviewWidth: 900 }, version: 3 }),
    });
    expect(readAdePanelLayout(base, vi.fn())).toEqual({ version: 0, workspaceWidth: 900 });
  });

  it('prefers a valid versioned envelope over the legacy blob', () => {
    const base = memoryStorage({
      [ADE_LAYOUT_STORAGE_KEY]: JSON.stringify({
        [LAYOUT_ENVELOPE_MARKER]: true,
        version: 1,
        preset: 'haru-ade',
        region: 'haru-thread-workspace',
        savedAt: 1,
        layout: { workspaceWidth: 640 },
      }),
      [ADE_LEGACY_PREFS_KEY]: JSON.stringify({ state: { reviewWidth: 900 }, version: 3 }),
    });
    expect(readAdePanelLayout(base, vi.fn())).toEqual({ version: 1, workspaceWidth: 640 });
  });

  it('clamps an out-of-range width and falls back on a non-number', () => {
    const wide = memoryStorage({
      [ADE_LEGACY_PREFS_KEY]: JSON.stringify({ state: { reviewWidth: 9000 } }),
    });
    expect(readAdePanelLayout(wide, vi.fn()).workspaceWidth).toBe(
      ADE_WORKSPACE_PANEL_SIZE.maxWidth,
    );

    const diagnostic = vi.fn();
    const broken = memoryStorage({
      [ADE_LEGACY_PREFS_KEY]: JSON.stringify({ state: { reviewWidth: 'wide' } }),
    });
    expect(readAdePanelLayout(broken, diagnostic)).toEqual({
      version: 0,
      workspaceWidth: ADE_WORKSPACE_PANEL_SIZE.defaultWidth,
    });
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'invalid-shape' }));
  });

  it('writes the versioned envelope', () => {
    const base = memoryStorage();
    expect(writeAdePanelLayout({ version: 1, workspaceWidth: 500 }, base, vi.fn())).toBe(true);
    const persisted = JSON.parse(base.getItem(ADE_LAYOUT_STORAGE_KEY) ?? '{}') as Record<string, unknown>;
    expect(persisted[LAYOUT_ENVELOPE_MARKER]).toBe(true);
    expect(persisted.layout).toEqual({ workspaceWidth: 500 });
  });

  it('refuses to overwrite an ADE envelope from a newer version', () => {
    const future = JSON.stringify({
      [LAYOUT_ENVELOPE_MARKER]: true,
      version: 99,
      preset: 'haru-ade',
      region: 'haru-thread-workspace',
      savedAt: 1,
      layout: { workspaceWidth: 600 },
    });
    const base = memoryStorage({ [ADE_LAYOUT_STORAGE_KEY]: future });
    const diagnostic = vi.fn();

    expect(writeAdePanelLayout({ version: 1, workspaceWidth: 500 }, base, diagnostic)).toBe(false);
    expect(base.getItem(ADE_LAYOUT_STORAGE_KEY)).toBe(future);
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'unknown-version' }));
  });
});

describe('versioned layout write guards', () => {
  it('drops writes from a hidden surface or a degenerate layout', () => {
    // A real layout on the visible surface: persist.
    expect(shouldPersistLayout({ 'tool-panel': 20, center: 80 }, true)).toBe(true);
    // Hidden surface: the group measured 0 and must not overwrite the saved layout.
    expect(shouldPersistLayout({ 'tool-panel': 20, center: 80 }, false)).toBe(false);
    // Visible but degenerate (minimized / display:none before the flag updates).
    expect(shouldPersistLayout({ 'tool-panel': 0, center: 0 }, true)).toBe(false);
    expect(shouldPersistLayout({}, true)).toBe(false);
  });

  it('refuses to overwrite a future envelope even without a prior read', () => {
    const future = JSON.stringify({
      [LAYOUT_ENVELOPE_MARKER]: true,
      version: 99,
      preset: 'haru-ide',
      region: 'haru-main-layout',
      savedAt: 1,
      layout: { 'tool-panel': 20, center: 50, 'chat-panel': 30 },
    });
    const base = memoryStorage({ [KEY]: future });
    const diagnostic = vi.fn();
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: diagnostic,
    });

    // setItem without the getItem that would have locked the key.
    storage.setItem(KEY, JSON.stringify({ 'tool-panel': 10, center: 80, 'chat-panel': 10 }));
    expect(base.getItem(KEY)).toBe(future);
    expect(storage.lockedKeys()).toEqual([KEY]);
    expect(diagnostic).toHaveBeenCalledWith(expect.objectContaining({ reason: 'unknown-version' }));
  });

  it('does not promote an unreadable older envelope to the current version', () => {
    const stale = JSON.stringify({
      [LAYOUT_ENVELOPE_MARKER]: true,
      version: 0,
      preset: 'haru-ide',
      region: 'haru-main-layout',
      savedAt: 1,
      layout: { 'retired-panel': 100 },
    });
    const base = memoryStorage({ [KEY]: stale });
    const storage = createLayoutStorage({
      base,
      region: IDE_MAIN_REGION_SPEC,
      preset: IDE_LAYOUT.id,
      onDiagnostic: vi.fn(),
    });

    expect(storage.getItem(KEY)).toBeNull();
    // Still the old envelope: a rejected payload is never rewritten as current.
    expect(JSON.parse(base.getItem(KEY) ?? '{}').version).toBe(0);
  });
});
