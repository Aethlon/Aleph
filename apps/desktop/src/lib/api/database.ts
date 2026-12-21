import { invoke } from '../transport';
import { artifactCreateDiagram, type ArtifactDetail } from './artifacts';

export type DatabaseKind = 'sqlite' | 'postgres';
export type DatabaseSslMode = 'disable' | 'prefer' | 'require';

/** Values a result cell can hold. `json`/`jsonb` columns arrive as objects. */
export type DatabaseCell =
  | string
  | number
  | boolean
  | null
  | Record<string, unknown>
  | unknown[];

export interface DatabaseProfile {
  id: string;
  name: string;
  kind: DatabaseKind | string;
  /** SQLite file path; empty for PostgreSQL. */
  path: string;
  readOnly: boolean;
  host: string;
  port: number;
  database: string;
  user: string;
  sslMode: DatabaseSslMode | string;
  /** Opt-in: accept a self-signed / untrusted TLS certificate. */
  sslInsecure: boolean;
  /** Write-only. Blank keeps the stored password. */
  password?: string | null;
  /** True when a password is stored; the secret itself never crosses IPC. */
  hasPassword: boolean;
}

export interface DatabaseColumn {
  name: string;
  declType: string | null;
}

export interface DatabaseForeignKey {
  table: string;
  from: string;
  to: string;
}

export interface DatabaseTable {
  name: string;
  /** Non-public PostgreSQL schema. Absent for SQLite and `public`. */
  schema?: string;
  kind: string;
  columns: DatabaseColumn[];
  indexes: string[];
  foreignKeys: DatabaseForeignKey[];
}

export interface DatabaseSchema {
  profileId: string;
  kind: DatabaseKind | string;
  /** SQLite path or `host:port/database`. */
  location: string;
  readOnly: boolean;
  tables: DatabaseTable[];
}

export interface DatabaseQueryResult {
  columns: DatabaseColumn[];
  rows: DatabaseCell[][];
  rowsAffected: number;
  elapsedMs: number;
  truncated: boolean;
}

export function dbListProfiles(): Promise<DatabaseProfile[]> {
  return invoke('db_list_profiles');
}

export function dbSaveProfile(profile: DatabaseProfile): Promise<DatabaseProfile[]> {
  return invoke('db_save_profile', { profile });
}

export function dbDeleteProfile(id: string): Promise<DatabaseProfile[]> {
  return invoke('db_delete_profile', { id });
}

/** Connect with an unsaved draft; returns the server banner. */
export function dbTestProfile(profile: DatabaseProfile): Promise<string> {
  return invoke('db_test_profile', { profile });
}

export function dbOpen(profileId: string): Promise<DatabaseSchema> {
  return invoke('db_open', { profileId });
}

export function dbSchema(profileId: string): Promise<DatabaseSchema> {
  return invoke('db_schema', { profileId });
}

export function dbClose(profileId: string): Promise<void> {
  return invoke('db_close', { profileId });
}

export function dbQuery(profileId: string, sql: string, maxRows = 500): Promise<DatabaseQueryResult> {
  return invoke('db_query', { profileId, sql, maxRows });
}

export interface SchemaDiagramArtifactInput {
  title: string;
  /** Card document (`{nodes, edges}`) built from the live schema. */
  document: unknown;
  projectDir?: string | null;
}

/**
 * Persist the live schema as an Excalidraw diagram artifact. The document is
 * laid out by the frontend viewer, so the artifact stays editable and can be
 * reopened in the Artifacts workspace on any surface.
 */
export function dbSaveSchemaDiagram(
  input: SchemaDiagramArtifactInput,
): Promise<ArtifactDetail | null> {
  return artifactCreateDiagram({
    title: input.title,
    source: input.document,
    projectDir: input.projectDir,
  });
}
