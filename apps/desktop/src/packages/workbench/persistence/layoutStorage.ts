import type { RegionSpec, SizeSpec } from '../types';
import { panelIds } from '../types';
import { ADE_WORKSPACE_PANEL_SIZE } from '../layouts/ade.layout';

/**
 * Versioned layout persistence.
 *
 * react-resizable-panels stores a plain JSON object per group under
 * `react-resizable-panels:<group id>`. That has no version and no shape guard,
 * so a stale or hand-edited value could silently describe a layout that no
 * longer matches the shell. This module wraps the same physical key in a small
 * versioned envelope while keeping the library's payload untouched:
 *
 *   { "$haruLayout": true, "version": 1, "preset": "haru-ide",
 *     "region": "haru-main-layout", "savedAt": 0, "layout": { ...library... } }
 *
 * Rules:
 * - A legacy raw library value is migrated in place and still returned, so an
 *   existing user keeps their layout.
 * - A valid current envelope is returned unchanged.
 * - Invalid JSON, an invalid shape, unknown panel ids or a *future* version
 *   fall back to defaults and report a diagnostic. They never throw, and a
 *   future version is never overwritten (the user may downgrade back).
 */

export const LAYOUT_ENVELOPE_MARKER = '$haruLayout';
export const LAYOUT_STORAGE_VERSION = 1;

export type LayoutStorageLike = Pick<Storage, 'getItem' | 'setItem'>;

export type LayoutDiagnosticReason =
  | 'storage-unavailable'
  | 'invalid-json'
  | 'invalid-shape'
  | 'unknown-panels'
  | 'unknown-version'
  | 'write-rejected';

export interface LayoutDiagnostic {
  key: string;
  reason: LayoutDiagnosticReason;
  detail?: string;
}

export type LayoutDiagnosticSink = (diagnostic: LayoutDiagnostic) => void;

/** Default sink: a warning, never a throw. */
export const reportLayoutDiagnostic: LayoutDiagnosticSink = (diagnostic) => {
  if (typeof console === 'undefined') return;
  const suffix = diagnostic.detail ? `: ${diagnostic.detail}` : '';
  console.warn(`[haru-layout] ${diagnostic.reason} (${diagnostic.key})${suffix}`);
};

interface LayoutEnvelope {
  [LAYOUT_ENVELOPE_MARKER]: true;
  version: number;
  preset: string;
  region: string;
  savedAt: number;
  layout: unknown;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function getDefaultStorage(): LayoutStorageLike | null {
  try {
    return typeof window !== 'undefined' ? window.localStorage : null;
  } catch {
    return null;
  }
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

function parseJson(raw: string): { ok: true; value: unknown } | { ok: false } {
  try {
    return { ok: true, value: JSON.parse(raw) as unknown };
  } catch {
    return { ok: false };
  }
}

function asEnvelope(value: unknown): LayoutEnvelope | null {
  if (!isRecord(value)) return null;
  if (value[LAYOUT_ENVELOPE_MARKER] !== true) return null;
  if (typeof value.version !== 'number' || !Number.isFinite(value.version)) return null;
  if (typeof value.region !== 'string') return null;
  return value as unknown as LayoutEnvelope;
}

function makeEnvelope(
  preset: string,
  region: string,
  layout: unknown,
  version: number,
): LayoutEnvelope {
  return {
    [LAYOUT_ENVELOPE_MARKER]: true,
    version,
    preset,
    region,
    savedAt: Date.now(),
    layout,
  };
}

type PayloadCheck =
  | { ok: true }
  | { ok: false; reason: Extract<LayoutDiagnosticReason, 'invalid-shape' | 'unknown-panels'>; detail: string };

/**
 * The library payload is either flat (`{ panelId: percent }`) or, when it was
 * created with `panelIds`, nested (`{ "a,b": { layout: [n, n] } }`). Both forms
 * are accepted, but every panel id must belong to the region.
 */
export function checkLayoutPayload(layout: unknown, region: RegionSpec): PayloadCheck {
  if (!isRecord(layout)) return { ok: false, reason: 'invalid-shape', detail: 'layout is not an object' };
  const known = new Set(panelIds(region));
  const entries = Object.entries(layout);
  if (entries.length === 0) return { ok: false, reason: 'invalid-shape', detail: 'layout is empty' };

  const flat = entries.every(([, value]) => typeof value === 'number');
  if (flat) {
    const unknown = entries.map(([id]) => id).filter((id) => !known.has(id));
    if (unknown.length > 0) {
      return { ok: false, reason: 'unknown-panels', detail: unknown.join(', ') };
    }
    return { ok: true };
  }

  const nested = entries.every(([, value]) => isRecord(value) && Array.isArray(value.layout));
  if (!nested) return { ok: false, reason: 'invalid-shape', detail: 'mixed or non-numeric layout' };

  for (const [key, value] of entries) {
    const ids = key.split(',');
    if (ids.some((id) => !known.has(id))) {
      return { ok: false, reason: 'unknown-panels', detail: key };
    }
    const numbers = (value as { layout: unknown[] }).layout;
    if (numbers.length !== ids.length || !numbers.every((n) => typeof n === 'number')) {
      return { ok: false, reason: 'invalid-shape', detail: key };
    }
  }
  return { ok: true };
}

export interface CreateLayoutStorageOptions {
  base: LayoutStorageLike;
  region: RegionSpec;
  preset: string;
  version?: number;
  onDiagnostic?: LayoutDiagnosticSink;
}

export interface VersionedLayoutStorage extends LayoutStorageLike {
  /** Keys holding a newer envelope; these are never overwritten. */
  lockedKeys(): string[];
}

/**
 * Storage adapter for `useDefaultLayout({ id, storage })`.
 *
 * The returned object speaks the library's plain-JSON language on the outside
 * and the versioned envelope on disk.
 */
export function createLayoutStorage({
  base,
  region,
  preset,
  version = LAYOUT_STORAGE_VERSION,
  onDiagnostic = reportLayoutDiagnostic,
}: CreateLayoutStorageOptions): VersionedLayoutStorage {
  const locked = new Set<string>();
  const report = (key: string, reason: LayoutDiagnosticReason, detail?: string) =>
    onDiagnostic({ key, reason, detail });

  return {
    getItem(key: string): string | null {
      const raw = safeGet(base, key);
      if (raw === null) return null;

      const parsed = parseJson(raw);
      if (!parsed.ok) {
        report(key, 'invalid-json');
        return null;
      }

      const envelope = asEnvelope(parsed.value);
      if (!envelope) {
        // Legacy: the library's raw payload. Validate before adopting it.
        const check = checkLayoutPayload(parsed.value, region);
        if (!check.ok) {
          report(key, check.reason, check.detail);
          return null;
        }
        const migrated = makeEnvelope(preset, region.id, parsed.value, version);
        if (!safeSet(base, key, JSON.stringify(migrated))) report(key, 'write-rejected');
        return JSON.stringify(parsed.value);
      }

      if (envelope.region !== region.id) {
        report(key, 'invalid-shape', `region ${envelope.region} != ${region.id}`);
        return null;
      }
      if (envelope.version > version) {
        // Do not touch it: a newer build wrote it and may still be in use.
        locked.add(key);
        report(key, 'unknown-version', `v${envelope.version} > v${version}`);
        return null;
      }
      // Validate before rewriting: migrating an unreadable payload would
      // promote it to the current version and lose the reason it was rejected.
      const check = checkLayoutPayload(envelope.layout, region);
      if (!check.ok) {
        report(key, check.reason, check.detail);
        return null;
      }
      if (envelope.version < version) {
        // No shape migrations exist yet; a future version adds them here.
        const migrated = makeEnvelope(preset, region.id, envelope.layout, version);
        if (!safeSet(base, key, JSON.stringify(migrated))) report(key, 'write-rejected');
      }
      return JSON.stringify(envelope.layout);
    },

    setItem(key: string, value: string): void {
      if (locked.has(key)) {
        report(key, 'unknown-version', 'refusing to overwrite a newer layout');
        return;
      }
      // The library normally reads before it writes, but a write must not
      // depend on that: check the stored envelope itself before overwriting it.
      const existing = parseJson(safeGet(base, key) ?? 'null');
      if (existing.ok) {
        const envelope = asEnvelope(existing.value);
        if (envelope && envelope.version > version) {
          locked.add(key);
          report(key, 'unknown-version', 'refusing to overwrite a newer layout');
          return;
        }
      }
      const parsed = parseJson(value);
      if (!parsed.ok) {
        report(key, 'invalid-json');
        return;
      }
      const check = checkLayoutPayload(parsed.value, region);
      if (!check.ok) {
        report(key, check.reason, check.detail);
        return;
      }
      const envelope = makeEnvelope(preset, region.id, parsed.value, version);
      if (!safeSet(base, key, JSON.stringify(envelope))) report(key, 'write-rejected');
    },

    lockedKeys: () => [...locked],
  };
}

/* ------------------------------------------------------------------------- *
 * ADE panel layout
 *
 * The agent window persists its activity-dock width through zustand's
 * `haru-agent-storage` blob (`state.reviewWidth`), not through a resizable
 * group. This codec reads that legacy value, validates it against the ADE
 * preset, and can write the versioned form. Wiring the ADE's ConversationView
 * to read it is the next slice; until then `prefs.reviewWidth` stays the live
 * source and this module only migrates/validates.
 * ------------------------------------------------------------------------- */

export const ADE_LAYOUT_STORAGE_KEY = 'haru-ade-layout';
export const ADE_LEGACY_PREFS_KEY = 'haru-agent-storage';

export interface AdePanelLayout {
  /** 0 means "migrated from the legacy prefs blob". */
  version: number;
  workspaceWidth: number;
}

function clampWorkspaceWidth(width: number): number {
  const { minWidth, maxWidth } = ADE_WORKSPACE_PANEL_SIZE;
  return Math.min(maxWidth, Math.max(minWidth, Math.round(width)));
}

function validWidth(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0;
}

/**
 * Read the ADE dock width, preferring the versioned envelope and falling back
 * to the legacy zustand blob. Invalid input returns the default width.
 */
export function readAdePanelLayout(
  storage: LayoutStorageLike | null = getDefaultStorage(),
  onDiagnostic: LayoutDiagnosticSink = reportLayoutDiagnostic,
): AdePanelLayout {
  const fallback: AdePanelLayout = {
    version: 0,
    workspaceWidth: ADE_WORKSPACE_PANEL_SIZE.defaultWidth,
  };

  const raw = safeGet(storage, ADE_LAYOUT_STORAGE_KEY);
  if (raw !== null) {
    const parsed = parseJson(raw);
    if (!parsed.ok) {
      onDiagnostic({ key: ADE_LAYOUT_STORAGE_KEY, reason: 'invalid-json' });
      return fallback;
    }
    const envelope = asEnvelope(parsed.value);
    if (!envelope) {
      onDiagnostic({ key: ADE_LAYOUT_STORAGE_KEY, reason: 'invalid-shape' });
      return fallback;
    }
    if (envelope.version > LAYOUT_STORAGE_VERSION) {
      onDiagnostic({
        key: ADE_LAYOUT_STORAGE_KEY,
        reason: 'unknown-version',
        detail: `v${envelope.version}`,
      });
      return fallback;
    }
    const width = isRecord(envelope.layout) ? envelope.layout.workspaceWidth : undefined;
    if (!validWidth(width)) {
      onDiagnostic({ key: ADE_LAYOUT_STORAGE_KEY, reason: 'invalid-shape', detail: 'workspaceWidth' });
      return fallback;
    }
    return { version: envelope.version, workspaceWidth: clampWorkspaceWidth(width) };
  }

  // Legacy: zustand persist writes { state: { reviewWidth }, version }.
  const legacyRaw = safeGet(storage, ADE_LEGACY_PREFS_KEY);
  if (legacyRaw !== null) {
    const parsed = parseJson(legacyRaw);
    if (!parsed.ok) {
      onDiagnostic({ key: ADE_LEGACY_PREFS_KEY, reason: 'invalid-json' });
      return fallback;
    }
    const state = isRecord(parsed.value) && isRecord(parsed.value.state) ? parsed.value.state : parsed.value;
    const width = isRecord(state) ? state.reviewWidth : undefined;
    if (!validWidth(width)) {
      onDiagnostic({ key: ADE_LEGACY_PREFS_KEY, reason: 'invalid-shape', detail: 'reviewWidth' });
      return fallback;
    }
    return { version: 0, workspaceWidth: clampWorkspaceWidth(width) };
  }

  return fallback;
}

/** Persist the ADE dock width in the versioned envelope. */
export function writeAdePanelLayout(
  layout: AdePanelLayout,
  storage: LayoutStorageLike | null = getDefaultStorage(),
  onDiagnostic: LayoutDiagnosticSink = reportLayoutDiagnostic,
): boolean {
  // A newer build may own the key; never overwrite what this one cannot read.
  const existing = parseJson(safeGet(storage, ADE_LAYOUT_STORAGE_KEY) ?? 'null');
  if (existing.ok) {
    const envelope = asEnvelope(existing.value);
    if (envelope && envelope.version > LAYOUT_STORAGE_VERSION) {
      onDiagnostic({
        key: ADE_LAYOUT_STORAGE_KEY,
        reason: 'unknown-version',
        detail: `v${envelope.version}`,
      });
      return false;
    }
  }
  const envelope = makeEnvelope(
    'haru-ade',
    'haru-thread-workspace',
    { workspaceWidth: clampWorkspaceWidth(layout.workspaceWidth) },
    LAYOUT_STORAGE_VERSION,
  );
  if (!safeSet(storage, ADE_LAYOUT_STORAGE_KEY, JSON.stringify(envelope))) {
    onDiagnostic({ key: ADE_LAYOUT_STORAGE_KEY, reason: 'write-rejected' });
    return false;
  }
  return true;
}

/** Convenience for presets: read a size in pixels, or undefined. */
export function sizeInPixels(size: SizeSpec | undefined): number | undefined {
  return size?.unit === 'px' ? size.value : undefined;
}

/**
 * Whether a reported layout change is worth persisting.
 *
 * A hidden surface (or a window minimized to 0x0) measures every panel at
 * zero; writing that would replace the user's real layout with a collapsed
 * one. The layout is a map of positive sizes, so a payload with no positive
 * entry is degenerate whatever unit it is in.
 */
export function shouldPersistLayout(layout: Record<string, number>, surfaceActive: boolean): boolean {
  if (!surfaceActive) return false;
  const sizes = Object.values(layout);
  return sizes.length > 0 && sizes.some((size) => size > 0);
}
