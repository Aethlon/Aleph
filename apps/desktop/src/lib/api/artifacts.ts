/**
 * Artifact registry backend contract.
 *
 * One typed boundary over the `artifact_*` Tauri commands. Command arguments
 * are camelCase (Tauri's convention); artifact records use the backend's
 * snake_case wire fields and are normalised here once so the UI can speak one
 * shape. Legacy artifacts (`legacy-*`) are always read-only.
 */

import { invoke } from '../transport';

export const ARTIFACT_TYPES = [
  'canvas',
  'prototype',
  'visualization',
  'notebook',
  'workflow',
  'tool',
  'document',
  'excalidraw',
  'custom',
] as const;

export type ArtifactType = (typeof ARTIFACT_TYPES)[number];
export type ArtifactMode = 'instant' | 'programmable';

export interface ArtifactSummary {
  id: string;
  project_dir: string;
  session_id: string | null;
  agent_id: string | null;
  title: string;
  type: ArtifactType;
  renderer: string;
  version: number;
  created_at_ms: number;
  updated_at_ms: number;
  read_only: boolean;
  legacy_source?: string | null;
}

export interface ArtifactDetail extends ArtifactSummary {
  source: string;
  state: Record<string, unknown>;
  dependencies: string[];
  permissions: string[];
  references: unknown;
  versions_count: number;
  mode?: string;
}

export interface ArtifactVersion {
  id: string;
  artifact_id: string;
  version: number;
  title: string;
  type: ArtifactType;
  renderer: string;
  source: string;
  state: Record<string, unknown>;
  dependencies: string[];
  permissions: string[];
  references: unknown;
  created_at_ms: number;
}

export interface ArtifactCreateInput {
  title: string;
  type: ArtifactType;
  renderer: string;
  project_dir?: string | null;
  session_id?: string | null;
  agent_id?: string | null;
  mode?: ArtifactMode;
  source?: string;
  state?: Record<string, unknown>;
  dependencies?: string[];
  permissions?: string[];
  references?: unknown;
}

export interface ArtifactPatch {
  title?: string;
  type?: ArtifactType;
  renderer?: string;
  mode?: string;
  source?: string;
  state?: Record<string, unknown>;
  dependencies?: string[];
  permissions?: string[];
  references?: unknown;
}

export interface ArtifactListFilter {
  dir?: string;
  typeFilter?: ArtifactType | 'all' | string;
  renderer?: string;
  query?: string;
}

export interface ArtifactExecution {
  mode: 'sandbox';
  artifact_id: string;
  renderer: string;
  type: ArtifactType;
  source: string;
  state: Record<string, unknown>;
  permissions: string[];
  input?: unknown;
}

/* -- Normalisation --------------------------------------------------------- */

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function pick(source: Record<string, unknown>, ...keys: string[]): unknown {
  for (const key of keys) {
    if (source[key] !== undefined) return source[key];
  }
  return undefined;
}

function text(value: unknown, fallback = ''): string {
  return typeof value === 'string' ? value : fallback;
}

function nullableText(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

function number(value: unknown, fallback = 0): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

function stringList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.filter((entry): entry is string => typeof entry === 'string');
}

function asType(value: unknown): ArtifactType {
  const raw = text(value).toLowerCase();
  return (ARTIFACT_TYPES as readonly string[]).includes(raw)
    ? (raw as ArtifactType)
    : 'custom';
}

export function adaptArtifactSummary(raw: unknown): ArtifactSummary {
  const wire = record(raw);
  const id = text(pick(wire, 'id'));
  if (!id) throw new Error('Artifact backend response is missing id.');
  const createdAt = number(pick(wire, 'created_at_ms', 'createdAtMs'), Date.now());
  const updatedAt = number(pick(wire, 'updated_at_ms', 'updatedAtMs'), createdAt);
  return {
    id,
    project_dir: text(pick(wire, 'project_dir', 'projectDir')),
    session_id: nullableText(pick(wire, 'session_id', 'sessionId')),
    agent_id: nullableText(pick(wire, 'agent_id', 'agentId')),
    title: text(pick(wire, 'title'), 'Untitled artifact'),
    type: asType(pick(wire, 'type')),
    renderer: text(pick(wire, 'renderer'), 'default'),
    version: number(pick(wire, 'version'), 1),
    created_at_ms: createdAt,
    updated_at_ms: updatedAt,
    read_only: pick(wire, 'read_only', 'readOnly') === true || id.startsWith('legacy-'),
    legacy_source: nullableText(pick(wire, 'legacy_source', 'legacySource')),
  };
}

export function adaptArtifactDetail(raw: unknown): ArtifactDetail {
  const wire = record(raw);
  const summary = adaptArtifactSummary(wire);
  return {
    ...summary,
    source: text(pick(wire, 'source')),
    state: record(pick(wire, 'state')),
    dependencies: stringList(pick(wire, 'dependencies')),
    permissions: stringList(pick(wire, 'permissions')),
    references: pick(wire, 'references') ?? null,
    versions_count: number(pick(wire, 'versions_count', 'versionsCount'), 0),
    mode: nullableText(pick(wire, 'mode')) ?? undefined,
  };
}

export function adaptArtifactVersion(raw: unknown): ArtifactVersion {
  const wire = record(raw);
  const artifactId = text(pick(wire, 'artifact_id', 'artifactId'));
  const id = text(pick(wire, 'id')) || `${artifactId}@${number(pick(wire, 'version'), 1)}`;
  return {
    id,
    artifact_id: artifactId,
    version: number(pick(wire, 'version'), 1),
    title: text(pick(wire, 'title'), 'Untitled artifact'),
    type: asType(pick(wire, 'type')),
    renderer: text(pick(wire, 'renderer'), 'default'),
    source: text(pick(wire, 'source')),
    state: record(pick(wire, 'state')),
    dependencies: stringList(pick(wire, 'dependencies')),
    permissions: stringList(pick(wire, 'permissions')),
    references: pick(wire, 'references') ?? null,
    created_at_ms: number(pick(wire, 'created_at_ms', 'createdAtMs'), 0),
  };
}

export function adaptArtifactExecution(raw: unknown): ArtifactExecution {
  const wire = record(raw);
  return {
    mode: 'sandbox',
    artifact_id: text(pick(wire, 'artifact_id', 'artifactId')),
    renderer: text(pick(wire, 'renderer')),
    type: asType(pick(wire, 'type')),
    source: text(pick(wire, 'source')),
    state: record(pick(wire, 'state')),
    permissions: stringList(pick(wire, 'permissions')),
    input: pick(wire, 'input'),
  };
}

function maybeDetail(raw: unknown): ArtifactDetail | null {
  const wire = record(raw);
  return text(pick(wire, 'id')) ? adaptArtifactDetail(raw) : null;
}

/* -- Commands -------------------------------------------------------------- */

export async function artifactList(filter: ArtifactListFilter = {}): Promise<ArtifactSummary[]> {
  const raw = await invoke<unknown>('artifact_list', {
    dir: filter.dir,
    typeFilter: filter.typeFilter,
    renderer: filter.renderer,
    query: filter.query,
  });
  return Array.isArray(raw) ? raw.map(adaptArtifactSummary) : [];
}

export async function artifactGet(id: string): Promise<ArtifactDetail> {
  return adaptArtifactDetail(await invoke<unknown>('artifact_get', { id }));
}

export async function artifactCreate(input: ArtifactCreateInput): Promise<ArtifactDetail | null> {
  return maybeDetail(await invoke<unknown>('artifact_create', { input }));
}

export interface ArtifactDiagramInput {
  title: string;
  /** Card document (`{nodes, edges}`), raw Excalidraw scene, or their JSON text. */
  source: unknown;
  projectDir?: string | null;
  sessionId?: string | null;
  agentId?: string | null;
}

/**
 * Create an Excalidraw diagram artifact. The workspace renders `excalidraw`
 * artifacts with the same viewer as chat, accepting either a card document or
 * a raw `.excalidraw` scene as the source.
 */
export async function artifactCreateDiagram(
  input: ArtifactDiagramInput,
): Promise<ArtifactDetail | null> {
  const source =
    typeof input.source === 'string'
      ? input.source
      : JSON.stringify(input.source ?? null, null, 2);
  return artifactCreate({
    title: input.title.trim() || 'Diagram',
    type: 'excalidraw',
    renderer: 'excalidraw',
    project_dir: input.projectDir ?? null,
    session_id: input.sessionId ?? null,
    agent_id: input.agentId ?? null,
    source,
  });
}

export async function artifactUpdate(
  id: string,
  patch: ArtifactPatch,
): Promise<ArtifactDetail | null> {
  return maybeDetail(await invoke<unknown>('artifact_update', { id, patch }));
}

export async function artifactPatch(
  id: string,
  patch: ArtifactPatch,
): Promise<ArtifactDetail | null> {
  return maybeDetail(await invoke<unknown>('artifact_patch', { id, patch }));
}

export async function artifactLink(
  fromId: string,
  toId: string,
  relation?: string,
): Promise<unknown> {
  return invoke<unknown>('artifact_link', { fromId, toId, relation });
}

export async function artifactExport(id: string): Promise<string> {
  const raw = await invoke<unknown>('artifact_export', { id });
  if (typeof raw === 'string') return raw;
  return JSON.stringify(raw ?? null, null, 2);
}

export async function artifactRestore(id: string, version: number): Promise<unknown> {
  return invoke<unknown>('artifact_restore', { id, version });
}

export async function artifactVersions(id: string): Promise<ArtifactVersion[]> {
  const raw = await invoke<unknown>('artifact_versions', { id });
  return Array.isArray(raw) ? raw.map(adaptArtifactVersion) : [];
}

export async function artifactDelete(id: string): Promise<unknown> {
  return invoke<unknown>('artifact_delete', { id });
}

export async function artifactExecute(
  id: string,
  input?: unknown,
): Promise<ArtifactExecution> {
  return adaptArtifactExecution(await invoke<unknown>('artifact_execute', { id, input }));
}
