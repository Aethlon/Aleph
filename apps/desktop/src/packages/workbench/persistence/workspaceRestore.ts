import { useEffect, useMemo, useRef, useState } from 'react';
import type { LayoutPreset } from '../types';
import { panelIds } from '../types';
import {
  reportLayoutDiagnostic,
  type LayoutDiagnosticSink,
  type LayoutStorageLike,
} from './layoutStorage';

/**
 * Whole-workspace restore.
 *
 * `layoutStorage` versions each resizable region; this module versions the
 * *workspace* around them: which side view was open, what an expand should
 * reopen, the last active dock tab, and the per-region layouts. It exists
 * because those values were previously scattered across independent
 * localStorage keys with no version and no validation, so a removed panel id or
 * a renamed key could restore a blank pane.
 *
 * Rules mirror `layoutStorage`:
 * - a legacy v1 blob is migrated and rewritten, never dropped;
 * - unknown regions and panel ids are pruned (a panel that no longer exists
 *   must not be restored);
 * - a future version is reported and never overwritten;
 * - every failure falls back to defaults and never throws.
 */

export const WORKSPACE_SNAPSHOT_KEY = 'haru-workspace-snapshot';
/** The unversioned key the IDE wrote before this module existed. */
export const WORKSPACE_LEGACY_KEY = 'haru-workspace-last';
export const WORKSPACE_SNAPSHOT_VERSION = 2;
export const WORKSPACE_SNAPSHOT_MARKER = '$haruWorkspace';

export interface WorkspaceDockState {
  activeTab: string | null;
  tabs: string[];
}

export interface WorkspaceSnapshot {
  version: number;
  activePanel: string | null;
  lastPanel: string | null;
  /** Region id -> the library payload (`{ panelId: percent }`). */
  layouts: Record<string, Record<string, number>>;
  dock: WorkspaceDockState;
  savedAt: number;
}

export type WorkspaceSnapshotSource = 'current' | 'legacy' | 'default';

export interface ReadWorkspaceResult {
  snapshot: WorkspaceSnapshot;
  source: WorkspaceSnapshotSource;
  /** True when a legacy or older blob was rewritten in the current shape. */
  migrated: boolean;
}

export interface CaptureWorkspaceInput {
  activePanel: string | null;
  lastPanel: string | null;
  layouts?: Record<string, Record<string, number>>;
  dock?: Partial<WorkspaceDockState>;
  now?: number;
}

export function defaultWorkspaceSnapshot(now = Date.now()): WorkspaceSnapshot {
  return {
    version: WORKSPACE_SNAPSHOT_VERSION,
    activePanel: null,
    lastPanel: null,
    layouts: {},
    dock: { activeTab: null, tabs: [] },
    savedAt: now,
  };
}

export function captureWorkspaceSnapshot({
  activePanel,
  lastPanel,
  layouts = {},
  dock,
  now = Date.now(),
}: CaptureWorkspaceInput): WorkspaceSnapshot {
  return {
    version: WORKSPACE_SNAPSHOT_VERSION,
    activePanel,
    lastPanel,
    layouts,
    dock: { activeTab: dock?.activeTab ?? null, tabs: [...(dock?.tabs ?? [])] },
    savedAt: now,
  };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function safeGet(storage: LayoutStorageLike | null, key: string): string | null {
  if (!storage) return null;
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

function safeSet(storage: LayoutStorageLike | null, key: string, value: string): boolean {
  if (!storage) return false;
  try {
    storage.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}

function parse(raw: string | null): unknown {
  if (raw === null) return null;
  try {
    return JSON.parse(raw) as unknown;
  } catch {
    return null;
  }
}

function stringOrNull(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

/**
 * The pre-versioning shape: flat panel ids and one layout map. It may also be
 * the raw `haru-tool-panel-*` pair written by an older shell.
 */
interface LegacyWorkspace {
  panel?: unknown;
  last?: unknown;
  layout?: unknown;
}

function migrateLegacy(value: unknown): Partial<WorkspaceSnapshot> {
  if (!isRecord(value)) return {};
  const legacy = value as LegacyWorkspace;
  const layouts: Record<string, Record<string, number>> = {};
  if (isRecord(legacy.layout)) {
    const numbers: Record<string, number> = {};
    for (const [key, size] of Object.entries(legacy.layout)) {
      if (typeof size === 'number' && Number.isFinite(size)) numbers[key] = size;
    }
    if (Object.keys(numbers).length > 0) layouts['haru-main-layout'] = numbers;
  }
  return {
    activePanel: stringOrNull(legacy.panel),
    lastPanel: stringOrNull(legacy.last),
    layouts,
  };
}

interface SanitizeResult {
  snapshot: WorkspaceSnapshot;
  changed: boolean;
}

/** Drop regions and panel ids the current preset no longer declares. */
function sanitizeSnapshot(
  raw: Partial<WorkspaceSnapshot>,
  preset: LayoutPreset,
  onDiagnostic: LayoutDiagnosticSink,
): SanitizeResult {
  const knownRegions = new Set(preset.regions.map((region) => region.id));
  const layouts: Record<string, Record<string, number>> = {};
  let changed = false;

  for (const [regionId, layout] of Object.entries(raw.layouts ?? {})) {
    if (!knownRegions.has(regionId) || !isRecord(layout)) {
      onDiagnostic({ key: WORKSPACE_SNAPSHOT_KEY, reason: 'unknown-panels', detail: regionId });
      changed = true;
      continue;
    }
    const region = preset.regions.find((candidate) => candidate.id === regionId);
    const known = new Set(region ? panelIds(region) : []);
    const kept: Record<string, number> = {};
    for (const [panelId, size] of Object.entries(layout)) {
      if (known.has(panelId) && typeof size === 'number' && Number.isFinite(size)) kept[panelId] = size;
      else {
        onDiagnostic({ key: WORKSPACE_SNAPSHOT_KEY, reason: 'unknown-panels', detail: panelId });
        changed = true;
      }
    }
    if (Object.keys(kept).length > 0) layouts[regionId] = kept;
  }

  const dockRaw: Record<string, unknown> = isRecord(raw.dock) ? raw.dock : {};
  const dockTabs = Array.isArray(dockRaw.tabs)
    ? dockRaw.tabs.filter((tab): tab is string => typeof tab === 'string')
    : [];
  const activeTab = stringOrNull(dockRaw.activeTab);
  const dock: WorkspaceDockState = {
    activeTab: activeTab && dockTabs.includes(activeTab) ? activeTab : dockTabs[0] ?? null,
    tabs: dockTabs,
  };

  return {
    snapshot: {
      version: WORKSPACE_SNAPSHOT_VERSION,
      activePanel: stringOrNull(raw.activePanel),
      lastPanel: stringOrNull(raw.lastPanel),
      layouts,
      dock,
      savedAt: typeof raw.savedAt === 'number' ? raw.savedAt : Date.now(),
    },
    changed,
  };
}

export interface ReadWorkspaceOptions {
  storage?: LayoutStorageLike | null;
  preset: LayoutPreset;
  onDiagnostic?: LayoutDiagnosticSink;
}

/**
 * Read the workspace snapshot, migrating and pruning as needed.
 * Never throws; an unreadable store yields defaults.
 */
export function readWorkspaceSnapshot({
  storage = typeof window !== 'undefined' ? window.localStorage : null,
  preset,
  onDiagnostic = reportLayoutDiagnostic,
}: ReadWorkspaceOptions): ReadWorkspaceResult {
  const rawCurrent = parse(safeGet(storage, WORKSPACE_SNAPSHOT_KEY));

  if (isRecord(rawCurrent) && rawCurrent[WORKSPACE_SNAPSHOT_MARKER] === true) {
    const version = typeof rawCurrent.version === 'number' ? rawCurrent.version : 0;
    if (version > WORKSPACE_SNAPSHOT_VERSION) {
      // A newer build owns it; reading defaults is safe, writing is not.
      onDiagnostic({
        key: WORKSPACE_SNAPSHOT_KEY,
        reason: 'unknown-version',
        detail: `v${version} > v${WORKSPACE_SNAPSHOT_VERSION}`,
      });
      return { snapshot: defaultWorkspaceSnapshot(), source: 'default', migrated: false };
    }
    const base = version < WORKSPACE_SNAPSHOT_VERSION ? migrateLegacy(rawCurrent) : (rawCurrent as Partial<WorkspaceSnapshot>);
    const { snapshot, changed } = sanitizeSnapshot(base, preset, onDiagnostic);
    const migrated = version < WORKSPACE_SNAPSHOT_VERSION || changed;
    if (migrated) {
      if (!safeSet(storage, WORKSPACE_SNAPSHOT_KEY, JSON.stringify({ ...snapshot, [WORKSPACE_SNAPSHOT_MARKER]: true }))) {
        onDiagnostic({ key: WORKSPACE_SNAPSHOT_KEY, reason: 'write-rejected' });
      }
    }
    return { snapshot, source: 'current', migrated };
  }

  const legacy = parse(safeGet(storage, WORKSPACE_LEGACY_KEY));
  if (legacy !== null) {
    const { snapshot } = sanitizeSnapshot(migrateLegacy(legacy), preset, onDiagnostic);
    if (!safeSet(storage, WORKSPACE_SNAPSHOT_KEY, JSON.stringify({ ...snapshot, [WORKSPACE_SNAPSHOT_MARKER]: true }))) {
      onDiagnostic({ key: WORKSPACE_SNAPSHOT_KEY, reason: 'write-rejected' });
    }
    return { snapshot, source: 'legacy', migrated: true };
  }

  return { snapshot: defaultWorkspaceSnapshot(), source: 'default', migrated: false };
}

/** Write the snapshot. Returns false (and reports) when storage refuses it. */
export function writeWorkspaceSnapshot(
  snapshot: WorkspaceSnapshot,
  storage: LayoutStorageLike | null = typeof window !== 'undefined' ? window.localStorage : null,
  onDiagnostic: LayoutDiagnosticSink = reportLayoutDiagnostic,
): boolean {
  // A newer build owns the key: reading defaults is safe, writing over it is
  // not (the user may downgrade back and expect their layout).
  const existing = parse(safeGet(storage, WORKSPACE_SNAPSHOT_KEY));
  if (isRecord(existing) && existing[WORKSPACE_SNAPSHOT_MARKER] === true) {
    const version = typeof existing.version === 'number' ? existing.version : 0;
    if (version > WORKSPACE_SNAPSHOT_VERSION) {
      onDiagnostic({
        key: WORKSPACE_SNAPSHOT_KEY,
        reason: 'unknown-version',
        detail: `v${version} > v${WORKSPACE_SNAPSHOT_VERSION}`,
      });
      return false;
    }
  }
  const envelope = { ...snapshot, version: WORKSPACE_SNAPSHOT_VERSION, [WORKSPACE_SNAPSHOT_MARKER]: true };
  if (!safeSet(storage, WORKSPACE_SNAPSHOT_KEY, JSON.stringify(envelope))) {
    onDiagnostic({ key: WORKSPACE_SNAPSHOT_KEY, reason: 'write-rejected' });
    return false;
  }
  return true;
}

export interface UseWorkspaceRestoreOptions extends ReadWorkspaceOptions {
  /** Called once with the migrated snapshot after the first read. */
  onRestore?: (snapshot: WorkspaceSnapshot, result: ReadWorkspaceResult) => void;
}

export interface UseWorkspaceRestoreState {
  snapshot: WorkspaceSnapshot;
  source: WorkspaceSnapshotSource;
  migrated: boolean;
  /** Persist a new snapshot (no-op when a newer version owns the key). */
  save: (input: CaptureWorkspaceInput) => boolean;
}

/**
 * Read once on mount, hand the result to `onRestore`, and expose a `save`.
 * `onRestore` is held in a ref so a fresh callback does not re-trigger restore.
 */
export function useWorkspaceRestore({
  storage,
  preset,
  onDiagnostic,
  onRestore,
}: UseWorkspaceRestoreOptions): UseWorkspaceRestoreState {
  const [result] = useState<ReadWorkspaceResult>(() =>
    readWorkspaceSnapshot({ storage, preset, onDiagnostic }),
  );
  const restoreRef = useRef(onRestore);
  restoreRef.current = onRestore;

  useEffect(() => {
    restoreRef.current?.(result.snapshot, result);
  }, [result]);

  const save = useMemo(
    () =>
      (input: CaptureWorkspaceInput) =>
        writeWorkspaceSnapshot(captureWorkspaceSnapshot(input), storage ?? null, onDiagnostic),
    [storage, onDiagnostic],
  );

  return { snapshot: result.snapshot, source: result.source, migrated: result.migrated, save };
}
